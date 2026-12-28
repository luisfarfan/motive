/* Live captions for the `caption` overlay kind. One bitmap holds the last one
 * or two lines; a new partial result replaces it in place. It shares the chat's
 * CoreText helpers, row lifetime and lock order (graphics, then o->lock).
 *
 * Text is left-aligned from a fixed edge: centred lines would slide sideways
 * with every word that arrives. */
static bool overlay_caption_parse(NSDictionary *d,overlay_caption_config *c) {
    if (![d isKindOfClass:[NSDictionary class]]) return false;
    if ([d[@"style"] isEqual:@"box"]) c->style=CAPTION_BOX;
    else if ([d[@"style"] isEqual:@"band"]) c->style=CAPTION_BAND;
    else if ([d[@"style"] isEqual:@"outline"]) c->style=CAPTION_OUTLINE;
    else return false;
    return overlay_u32(d[@"width"],&c->width,320,1920) && overlay_u32(d[@"height"],&c->height,40,1080) &&
        overlay_u32(d[@"size"],&c->size,16,96) && overlay_u32(d[@"max_lines"],&c->max_lines,1,2) &&
        overlay_u32(d[@"color"],&c->color,0,0xffffff) && overlay_u32(d[@"background"],&c->background,0,0xffffff) &&
        overlay_unit(d[@"background_opacity"],&c->background_opacity);
}
/* `segments`: [{text, settled}], oldest first, each on its own line, so a
 * phrase that expires never rewraps the one being spoken. */
static bool overlay_caption_rasterize(const overlay_caption_config *c,NSArray *segments,chat_row *row) {
    double size=c->size,line=ceil(size*1.3),pad=round(size*.4),width=c->width-pad*2;
    CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CTFontRef font=CTFontCreateUIFontForLanguage(kCTFontUIFontEmphasizedSystem,size,NULL);
    CGColorRef settled=overlay_chat_color(space,c->color,1),partial=overlay_chat_color(space,c->color,.8);
    CTParagraphStyleRef style=overlay_chat_paragraph(0,kCTWritingDirectionNatural);
    NSMutableAttributedString *whole=[NSMutableAttributedString new];
    for (NSDictionary *segment in segments) {
        NSString *text=segment[@"text"];
        if (![text isKindOfClass:[NSString class]] || !text.length) continue;
        if (text.length>4000) text=[text substringFromIndex:text.length-4000];
        if (whole.length) [whole appendAttributedString:overlay_chat_run(@"\n",font,settled,style)];
        [whole appendAttributedString:overlay_chat_run(text,font,[segment[@"settled"] boolValue]?settled:partial,style)];
    }
    CTFramesetterRef setter=whole.length?CTFramesetterCreateWithAttributedString((__bridge CFAttributedStringRef)whole):NULL;
    CGPathRef path=CGPathCreateWithRect(CGRectMake(0,0,width,1000000),NULL);
    CTFrameRef frame=setter?CTFramesetterCreateFrame(setter,CFRangeMake(0,0),path,NULL):NULL;
    NSArray *lines=frame?(__bridge NSArray *)CTFrameGetLines(frame):@[];
    NSUInteger count=MIN(lines.count,(NSUInteger)c->max_lines);bool ok=false;
    if (count) {
        row->width=c->width;row->height=(uint32_t)fmin(c->height,count*line+pad);
        CGContextRef g=overlay_chat_context(row,space);
        if (g) {
            double ascent=CTFontGetAscent(font),descent=CTFontGetDescent(font);
            if (c->style==CAPTION_BAND)
                overlay_chat_box(g,space,CGRectMake(0,0,row->width,row->height),size*.3,c->background,c->background_opacity);
            for (NSUInteger pass=0;pass<2;pass++) for (NSUInteger i=0;i<count;i++) {
                CTLineRef each=(__bridge CTLineRef)lines[lines.count-count+i];
                double top=row->height-pad/2-line*i,used=CTLineGetTypographicBounds(each,NULL,NULL,NULL)-CTLineGetTrailingWhitespaceWidth(each);
                if (!pass) {
                    if (c->style==CAPTION_BOX && used>0)
                        overlay_chat_box(g,space,CGRectMake(0,top-line,fmin(row->width,used+pad*2),line),size*.18,c->background,c->background_opacity);
                    continue;
                }
                double baseline=top-line+(line-ascent-descent)/2+descent;
                if (c->style==CAPTION_OUTLINE) {
                    CGColorRef black=overlay_chat_color(space,0,.95);CGContextSaveGState(g);
                    CGContextSetShadowWithColor(g,CGSizeMake(0,-size*.03),size*.14,black);
                    CGContextSetStrokeColorWithColor(g,black);CGContextSetLineWidth(g,size*.14);
                    CGContextSetLineJoin(g,kCGLineJoinRound);CGContextSetTextDrawingMode(g,kCGTextStroke);
                    CGContextSetTextPosition(g,pad,baseline);
                    /* Runs carry their own fill colour, so only the stroke changes here. */
                    CTLineDraw(each,g);CGContextRestoreGState(g);CGColorRelease(black);
                }
                CGContextSetTextDrawingMode(g,kCGTextFill);
                CGContextSetTextPosition(g,pad,baseline);CTLineDraw(each,g);
            }
            CGContextRelease(g);ok=true;
        }
    }
    if (frame) CFRelease(frame);
    if (setter) CFRelease(setter);
    CGPathRelease(path);CFRelease(style);CGColorRelease(settled);CGColorRelease(partial);CFRelease(font);CGColorSpaceRelease(space);
    return ok;
}
static void overlay_caption_draw(overlay_native *o) {
    gs_blend_state_push();gs_enable_blending(true);gs_blend_function(GS_BLEND_ONE,GS_BLEND_INVSRCALPHA);
    pthread_mutex_lock(&o->lock);struct overlay_chat *chat=o->chat;
    if (chat) {
        for (unsigned i=0;i<chat->trash_count;i++) gs_texture_destroy(chat->trash[i]);
        chat->trash_count=0;
        for (unsigned i=0;i<chat->count;i++) overlay_chat_draw_row(o,&chat->rows[i],0);
    }
    pthread_mutex_unlock(&o->lock);gs_blend_state_pop();
}
