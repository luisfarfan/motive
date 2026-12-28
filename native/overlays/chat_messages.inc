/* Engine entry points of the chat overlay: the live list, matched by id. */
static overlay_native *overlay_chat_find(motive_engine *e,const char *id) {
    for (size_t i=0;e && id && i<e->visual_count;i++) if (!strcmp(e->visuals[i]->id,id) && e->visuals[i]->extended) {
        overlay_native *o=overlay_from_source(e->visuals[i]->source);
        return o && o->config.kind==OV_CHAT?o:NULL;
    }
    return NULL;
}
uint64_t motive_chat_stamp(motive_engine *e,const char *id) {
    overlay_native *o=overlay_chat_find(e,id);if (!o) return 0;
    pthread_mutex_lock(&o->lock);uint64_t stamp=o->chat?o->chat->stamp:0;pthread_mutex_unlock(&o->lock);return stamp;
}
uint32_t motive_chat_count(motive_engine *e,const char *id) {
    overlay_native *o=overlay_chat_find(e,id);if (!o) return 0;
    pthread_mutex_lock(&o->lock);uint32_t count=o->chat?o->chat->shown:0;pthread_mutex_unlock(&o->lock);return count;
}
/* `messages` is the whole desired list, oldest first. Rows already on screen
 * are matched by id and only move. Owner thread. */
bool motive_chat_update(motive_engine *e,const char *id,const char *json) { @autoreleasepool {
    overlay_native *o=overlay_chat_find(e,id);if (!o || !json) return false;
    NSDictionary *raw=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json length:strlen(json)] options:0 error:NULL];
    if (![raw isKindOfClass:[NSDictionary class]]) return false;
    NSArray *messages=raw[@"messages"];uint64_t stamp=[raw[@"stamp"] unsignedLongLongValue];
    if (![messages isKindOfClass:[NSArray class]] || messages.count>20 || !stamp) return false;
    pthread_mutex_lock(&o->lock);
    if (!o->chat) o->chat=calloc(1,sizeof(*o->chat));
    struct overlay_chat *chat=o->chat;overlay_chat_config c=o->config.chat;
    uint64_t known[CHAT_ROWS];unsigned known_count=0;
    if (chat) for (unsigned i=0;i<chat->count;i++) if (!chat->rows[i].leaving) known[known_count++]=chat->rows[i].id;
    bool settle=chat && !chat->stamp,panel=chat && c.style==CHAT_PANEL && !chat->panel.width;
    pthread_mutex_unlock(&o->lock);
    if (!chat) return false;
    /* Rasterize outside the lock, newest first, only until the box is full. */
    chat_row fresh[20];memset(fresh,0,sizeof(fresh));unsigned fresh_count=0;
    chat_row backdrop;memset(&backdrop,0,sizeof(backdrop));
    if (panel) {overlay_chat_make_panel(&c,&backdrop);backdrop.alpha=1;}
    double budget=c.height*2.0;
    for (NSDictionary *m in messages.reverseObjectEnumerator) {
        if (budget<=0 || ![m isKindOfClass:[NSDictionary class]]) break;
        uint64_t mid=[m[@"id"] unsignedLongLongValue];bool have=false;
        for (unsigned i=0;i<known_count;i++) have|=known[i]==mid;
        if (have) continue;
        chat_row *row=&fresh[fresh_count];row->id=mid;
        if (overlay_chat_rasterize(&c,m,row)) {budget-=row->height;fresh_count++;}
        else memset(row,0,sizeof(*row));
    }
    pthread_mutex_lock(&o->lock);
    if (memcmp(&c,&o->config.chat,sizeof(c))) { /* Restyled meanwhile: the next beat retries. */
        pthread_mutex_unlock(&o->lock);
        for (unsigned i=0;i<fresh_count;i++) free(fresh[i].pixels);
        free(backdrop.pixels);return false;
    }
    if (backdrop.pixels) {overlay_chat_retire_locked(chat,&chat->panel);chat->panel=backdrop;}
    /* Append new rows in order; ids grow, so the array stays sorted by age. */
    while (chat->count+fresh_count>CHAT_ROWS) overlay_chat_remove_locked(chat,0);
    unsigned before=chat->count;
    for (unsigned i=fresh_count;i-->0;) chat->rows[chat->count++]=fresh[i];
    /* Place from the bottom up. A message that does not fit whole leaves. */
    float pad=c.style==CHAT_PANEL?roundf(c.size*.55f):0,gap=roundf(c.size*(c.style==CHAT_CARDS?.32f:.06f));
    float y=c.height-pad,entering=0;bool full=false;chat->shown=0;
    for (unsigned i=chat->count;i-->0;) {
        chat_row *row=&chat->rows[i];bool wanted=false;
        for (NSDictionary *m in messages) wanted|=[m[@"id"] unsignedLongLongValue]==row->id;
        full|=wanted && !row->leaving && y-row->height<pad-.5f && chat->shown;
        if (!wanted || full) row->leaving=true;
        float top=y-row->height;
        /* A removed row fades where it is unless newer ones push it up. */
        row->target=row->leaving && i<before?fminf(row->y,top):top;
        if (!row->leaving) {y=top-gap;chat->shown++;if (i>=before) entering+=row->height+gap;}
    }
    for (unsigned i=0;i<chat->count;i++) {
        chat_row *row=&chat->rows[i];
        if (i>=before) {row->y=settle?row->target:row->target+entering;row->alpha=settle?1:0;}
        if (settle) row->y=row->target;
    }
    for (unsigned i=chat->count;i-->before;) if (chat->rows[i].leaving) overlay_chat_remove_locked(chat,i);
    chat->stamp=stamp;
    pthread_mutex_unlock(&o->lock);return true;
}}
