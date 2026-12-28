/* Chat rows for the `chat` overlay kind. The owner thread rasterizes only the
 * rows that are new, with CoreText (emoji and every script macOS can draw);
 * the graphics thread uploads each bitmap once and then only moves quads.
 * Viewer text is always a plain attributed string: nothing in it is markup.
 * Lock order: graphics, then o->lock. The owner never enters graphics here;
 * textures it retires wait in `trash` until the next draw.
 */
#import <CoreText/CoreText.h>

#define CHAT_ROWS 48
#define CHAT_TRASH 128
#define CHAT_ENTER 0.22
#define CHAT_LEAVE 0.25
typedef struct {
    uint64_t id;
    uint8_t *pixels;
    gs_texture_t *texture;
    uint32_t width, height;
    float y, target, alpha;
    bool leaving;
} chat_row;
struct overlay_chat {
    chat_row rows[CHAT_ROWS];   /* oldest first; leaving rows keep their place */
    unsigned count, shown;
    chat_row panel;
    gs_texture_t *trash[CHAT_TRASH];
    unsigned trash_count;
    uint64_t stamp, newest;     /* highest id ever placed: older ones never return */
};
static bool overlay_chat_parse(NSDictionary *d,overlay_chat_config *c) {
    if (![d isKindOfClass:[NSDictionary class]]) return false;
    if ([d[@"style"] isEqual:@"cards"]) c->style=CHAT_CARDS;
    else if ([d[@"style"] isEqual:@"panel"]) c->style=CHAT_PANEL;
    else if ([d[@"style"] isEqual:@"minimal"]) c->style=CHAT_MINIMAL;
    else return false;
    return overlay_u32(d[@"width"],&c->width,200,1920) && overlay_u32(d[@"height"],&c->height,120,1080) &&
        overlay_u32(d[@"size"],&c->size,14,64) && overlay_u32(d[@"max_messages"],&c->max_messages,1,20) &&
        overlay_u32(d[@"color"],&c->color,0,0xffffff) && overlay_u32(d[@"accent"],&c->accent,0,0xffffff) &&
        overlay_u32(d[@"background"],&c->background,0,0xffffff) &&
        overlay_unit(d[@"background_opacity"],&c->background_opacity) && overlay_bool(d[@"show_platform"],&c->show_platform);
}
/* Called with o->lock held. */
static void overlay_chat_retire_locked(struct overlay_chat *chat,chat_row *row) {
    free(row->pixels);
    if (row->texture && chat->trash_count<CHAT_TRASH) chat->trash[chat->trash_count++]=row->texture;
    memset(row,0,sizeof(*row));
}
static void overlay_chat_remove_locked(struct overlay_chat *chat,unsigned index) {
    overlay_chat_retire_locked(chat,&chat->rows[index]);
    memmove(&chat->rows[index],&chat->rows[index+1],(chat->count-index-1)*sizeof(chat_row));
    chat->count--;
    memset(&chat->rows[chat->count],0,sizeof(chat_row));
}
static void overlay_chat_reset_locked(struct overlay_chat *chat) {
    while (chat->count) overlay_chat_remove_locked(chat,chat->count-1);
    overlay_chat_retire_locked(chat,&chat->panel);
    chat->shown=0;chat->stamp=0;chat->newest=0;
}
static void overlay_chat_destroy(struct overlay_chat *chat) {
    if (!chat) return;
    overlay_chat_reset_locked(chat);
    for (unsigned i=0;i<chat->trash_count;i++) gs_texture_destroy(chat->trash[i]);
    free(chat);
}
static void overlay_chat_tick_locked(struct overlay_chat *chat,float seconds) {
    float follow=1-expf(-fminf(seconds,.1f)*13);
    for (unsigned i=0;i<chat->count;) {
        chat_row *row=&chat->rows[i];
        row->y+=(row->target-row->y)*follow;
        if (fabsf(row->target-row->y)<.4f) row->y=row->target;
        row->alpha=fmaxf(0,fminf(1,row->alpha+(row->leaving?-seconds/(float)CHAT_LEAVE:seconds/(float)CHAT_ENTER)));
        if (row->leaving && row->alpha<=0) overlay_chat_remove_locked(chat,i); else i++;
    }
}

static CGColorRef overlay_chat_color(CGColorSpaceRef space,uint32_t rgb,double alpha) {
    CGFloat v[4]={((rgb>>16)&255)/255.0,((rgb>>8)&255)/255.0,(rgb&255)/255.0,alpha};
    return CGColorCreate(space,v);
}
static CGContextRef overlay_chat_context(chat_row *row,CGColorSpaceRef space) {
    row->pixels=calloc((size_t)row->width*row->height,4);
    if (!row->pixels) return NULL;
    CGContextRef g=CGBitmapContextCreate(row->pixels,row->width,row->height,8,(size_t)row->width*4,space,
        (CGBitmapInfo)kCGImageAlphaPremultipliedLast|kCGBitmapByteOrder32Big);
    if (!g) {free(row->pixels);row->pixels=NULL;}
    return g;
}
static void overlay_chat_box(CGContextRef g,CGColorSpaceRef space,CGRect rect,double radius,uint32_t rgb,double alpha) {
    CGColorRef color=overlay_chat_color(space,rgb,alpha);
    radius=fmin(radius,fmin(rect.size.width,rect.size.height)/2);
    CGPathRef path=CGPathCreateWithRoundedRect(rect,radius,radius,NULL);
    CGContextSetFillColorWithColor(g,color);CGContextAddPath(g,path);CGContextFillPath(g);
    CGPathRelease(path);CGColorRelease(color);
}
/* An own mark: a coloured tile with an abbreviation, never a platform's logo. */
static NSString *overlay_chat_mark(NSString *provider,uint32_t *rgb) {
    if ([provider isEqualToString:@"twitch"]) {*rgb=0x7d3fe0;return @"Tw";}
    if ([provider isEqualToString:@"youtube"]) {*rgb=0xc4302b;return @"YT";}
    if ([provider isEqualToString:@"kick"]) {*rgb=0x1f8a1f;return @"Ki";}
    if ([provider isEqualToString:@"tiktok"]) {*rgb=0x20262e;return @"TT";}
    *rgb=0x4b5a6a;return [provider isEqualToString:@"motive"]?@"M":@"S";
}
static NSAttributedString *overlay_chat_run(NSString *text,CTFontRef font,CGColorRef color,CTParagraphStyleRef style) {
    NSMutableDictionary *attributes=[@{(__bridge id)kCTFontAttributeName:(__bridge id)font,
        (__bridge id)kCTForegroundColorAttributeName:(__bridge id)color} mutableCopy];
    if (style) attributes[(__bridge id)kCTParagraphStyleAttributeName]=(__bridge id)style;
    return [[NSAttributedString alloc] initWithString:text attributes:attributes];
}
static CTParagraphStyleRef overlay_chat_paragraph(CGFloat indent,CTWritingDirection direction) {
    CTLineBreakMode mode=kCTLineBreakByWordWrapping;
    CTParagraphStyleSetting settings[]={
        {kCTParagraphStyleSpecifierFirstLineHeadIndent,sizeof(indent),&indent},
        {kCTParagraphStyleSpecifierBaseWritingDirection,sizeof(direction),&direction},
        {kCTParagraphStyleSpecifierLineBreakMode,sizeof(mode),&mode}};
    return CTParagraphStyleCreate(settings,3);
}
/* One message as a bitmap, at most six lines and never taller than the box. */
static bool overlay_chat_rasterize(const overlay_chat_config *c,NSDictionary *message,chat_row *row) {
    NSString *author=message[@"author"],*text=message[@"text"],*provider=message[@"provider"];
    if (![author isKindOfClass:[NSString class]] || ![text isKindOfClass:[NSString class]] ||
        ![provider isKindOfClass:[NSString class]] || author.length>256 || text.length>2048) return false;
    double size=c->size,line=ceil(size*1.32),outer=c->style==CHAT_PANEL?round(size*.55):0;
    double pad=c->style==CHAT_CARDS?round(size*.5):round(size*.2);
    double width=c->width-outer*2,mark=c->show_platform?round(size*1.12):0,indent=mark?mark+round(size*.35):0;
    unsigned limit=(unsigned)fmax(1,fmin(6,floor((c->height-outer*2-pad*2)/line)));
    CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CTFontRef regular=CTFontCreateUIFontForLanguage(kCTFontUIFontSystem,size,NULL);
    CTFontRef bold=CTFontCreateUIFontForLanguage(kCTFontUIFontEmphasizedSystem,size,NULL);
    CGColorRef color=overlay_chat_color(space,c->color,1),accent=overlay_chat_color(space,c->accent,1);
    CTParagraphStyleRef first=overlay_chat_paragraph(indent,kCTWritingDirectionLeftToRight);
    CTParagraphStyleRef natural=overlay_chat_paragraph(0,kCTWritingDirectionNatural);
    NSMutableAttributedString *whole=[NSMutableAttributedString new];
    /* Isolated, so a right-to-left name cannot reorder what follows it. */
    [whole appendAttributedString:overlay_chat_run([NSString stringWithFormat:@"\u2068%@\u2069",author],bold,accent,first)];
    if (c->style==CHAT_CARDS && limit>1) {
        [whole appendAttributedString:overlay_chat_run(@"\n",bold,accent,first)];
        [whole appendAttributedString:overlay_chat_run(text,regular,color,natural)];
    } else [whole appendAttributedString:overlay_chat_run([@"  " stringByAppendingString:text],regular,color,first)];
    CTFramesetterRef setter=CTFramesetterCreateWithAttributedString((__bridge CFAttributedStringRef)whole);
    CGPathRef path=CGPathCreateWithRect(CGRectMake(0,0,width-pad*2,100000),NULL);
    CTFrameRef frame=setter?CTFramesetterCreateFrame(setter,CFRangeMake(0,0),path,NULL):NULL;
    NSArray *lines=frame?(__bridge NSArray *)CTFrameGetLines(frame):@[];
    unsigned count=(unsigned)MIN((NSUInteger)limit,lines.count);
    bool ok=false;
    if (count) {
        CGPoint origins[6];CTFrameGetLineOrigins(frame,CFRangeMake(0,count),origins);
        CTLineRef last=(CTLineRef)CFRetain((__bridge CFTypeRef)lines[count-1]);
        if (lines.count>limit) {
            CFIndex start=CTLineGetStringRange(last).location;
            NSAttributedString *rest=[whole attributedSubstringFromRange:NSMakeRange(start,whole.length-start)];
            NSAttributedString *dots=overlay_chat_run(@"…",regular,color,NULL);
            CTLineRef full=CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)rest);
            CTLineRef token=CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)dots);
            CTLineRef cut=CTLineCreateTruncatedLine(full,width-pad*2-origins[count-1].x,kCTLineTruncationEnd,token);
            if (cut) {CFRelease(last);last=cut;}
            CFRelease(full);CFRelease(token);
        }
        double used=indent;
        for (unsigned i=0;i<count;i++) {
            CTLineRef each=i+1==count?last:(__bridge CTLineRef)lines[i];
            used=fmax(used,origins[i].x+CTLineGetTypographicBounds(each,NULL,NULL,NULL));
        }
        /* A card is as wide as its text; right-to-left lines need the full width. */
        bool rtl=false;
        for (unsigned i=0;i<count;i++) rtl|=origins[i].x>indent+1;
        row->width=(uint32_t)(c->style==CHAT_CARDS && !rtl?fmin(width,ceil(used+pad*2)):width);
        row->height=(uint32_t)fmin(c->height,ceil(count*line+pad*2));
        CGContextRef g=overlay_chat_context(row,space);
        if (g) {
            if (c->style==CHAT_CARDS)
                overlay_chat_box(g,space,CGRectMake(0,0,row->width,row->height),size*.45,c->background,c->background_opacity);
            if (mark) {
                uint32_t rgb;NSString *name=overlay_chat_mark(provider,&rgb);
                CGRect tile=CGRectMake(pad,row->height-pad-line+round((line-mark)/2),mark,mark);
                overlay_chat_box(g,space,tile,mark*.26,rgb,1);
                CTFontRef small=CTFontCreateUIFontForLanguage(kCTFontUIFontEmphasizedSystem,mark*.52,NULL);
                CGColorRef white=overlay_chat_color(space,0xffffff,1);
                CTLineRef label=CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)overlay_chat_run(name,small,white,NULL));
                double w=CTLineGetTypographicBounds(label,NULL,NULL,NULL);
                CGContextSetTextPosition(g,CGRectGetMidX(tile)-w/2,CGRectGetMidY(tile)-CTFontGetCapHeight(small)/2);
                CTLineDraw(label,g);CFRelease(label);CFRelease(small);CGColorRelease(white);
            }
            if (c->style==CHAT_MINIMAL) {
                CGColorRef shade=overlay_chat_color(space,0,.95);
                CGContextSetShadowWithColor(g,CGSizeMake(0,-size*.05),size*.18,shade);CGColorRelease(shade);
            }
            double descent=CTFontGetDescent(regular),ascent=CTFontGetAscent(regular);
            for (unsigned i=0;i<count;i++) {
                CTLineRef each=i+1==count?last:(__bridge CTLineRef)lines[i];
                CGContextSetTextPosition(g,pad+origins[i].x,row->height-pad-line*(i+1)+(line-ascent-descent)/2+descent);
                CTLineDraw(each,g);
            }
            CGContextRelease(g);ok=true;
        }
        CFRelease(last);
    }
    if (frame) CFRelease(frame);
    if (setter) CFRelease(setter);
    CGPathRelease(path);CFRelease(first);CFRelease(natural);CGColorRelease(color);CGColorRelease(accent);
    CFRelease(regular);CFRelease(bold);CGColorSpaceRelease(space);
    return ok;
}
static void overlay_chat_make_panel(const overlay_chat_config *c,chat_row *row) {
    CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    row->width=c->width;row->height=c->height;
    CGContextRef g=overlay_chat_context(row,space);
    if (g) {
        overlay_chat_box(g,space,CGRectMake(0,0,row->width,row->height),c->size*.6,c->background,c->background_opacity);
        CGContextRelease(g);
    }
    CGColorSpaceRelease(space);
}
/* Drawn inside the source's own target, whose size clips every row. */
static void overlay_chat_draw_row(overlay_native *o,chat_row *row,float x) {
    if (!row->texture && row->pixels) {
        row->texture=gs_texture_create(row->width,row->height,GS_RGBA,1,(const uint8_t **)&row->pixels,0);
        if (row->texture) {free(row->pixels);row->pixels=NULL;}
    }
    if (!row->texture || row->alpha<=0) return;
    gs_effect_set_texture(gs_effect_get_param_by_name(o->opacity_effect,"image"),row->texture);
    gs_effect_set_float(gs_effect_get_param_by_name(o->opacity_effect,"opacity"),row->alpha);
    gs_matrix_push();gs_matrix_translate3f(x,row->y,0);
    while (gs_effect_loop(o->opacity_effect,"Draw")) gs_draw_sprite(row->texture,0,row->width,row->height);
    gs_matrix_pop();
}
static void overlay_chat_draw(overlay_native *o,const overlay_native_config *c) {
    gs_blend_state_push();gs_enable_blending(true);gs_blend_function(GS_BLEND_ONE,GS_BLEND_INVSRCALPHA);
    pthread_mutex_lock(&o->lock);struct overlay_chat *chat=o->chat;
    if (chat) {
        for (unsigned i=0;i<chat->trash_count;i++) gs_texture_destroy(chat->trash[i]);
        chat->trash_count=0;
        float x=c->chat.style==CHAT_PANEL?roundf(c->chat.size*.55f):0;
        if (chat->panel.width) overlay_chat_draw_row(o,&chat->panel,0);
        for (unsigned i=0;i<chat->count;i++) overlay_chat_draw_row(o,&chat->rows[i],x);
    }
    pthread_mutex_unlock(&o->lock);gs_blend_state_pop();
}
