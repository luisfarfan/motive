/* Engine entry points of the caption overlay: the text shown right now. */
static overlay_native *overlay_caption_find(motive_engine *e,const char *id) {
    for (size_t i=0;e && id && i<e->visual_count;i++) if (!strcmp(e->visuals[i]->id,id) && e->visuals[i]->extended) {
        overlay_native *o=overlay_from_source(e->visuals[i]->source);
        return o && o->config.kind==OV_CAPTION?o:NULL;
    }
    return NULL;
}
uint64_t motive_caption_stamp(motive_engine *e,const char *id) {
    overlay_native *o=overlay_caption_find(e,id);if (!o) return 0;
    pthread_mutex_lock(&o->lock);uint64_t stamp=o->chat?o->chat->stamp:0;pthread_mutex_unlock(&o->lock);return stamp;
}
bool motive_caption_visible(motive_engine *e,const char *id) {
    overlay_native *o=overlay_caption_find(e,id);if (!o) return false;
    pthread_mutex_lock(&o->lock);bool shown=o->chat && o->chat->count && !o->chat->rows[0].leaving;pthread_mutex_unlock(&o->lock);return shown;
}
/* No segments fades the caption out. Owner thread. */
bool motive_caption_update(motive_engine *e,const char *id,const char *json) { @autoreleasepool {
    overlay_native *o=overlay_caption_find(e,id);if (!o || !json) return false;
    NSDictionary *raw=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:json length:strlen(json)] options:0 error:NULL];
    if (![raw isKindOfClass:[NSDictionary class]]) return false;
    NSArray *segments=raw[@"segments"];uint64_t stamp=[raw[@"stamp"] unsignedLongLongValue];
    if (![segments isKindOfClass:[NSArray class]] || !stamp) return false;
    pthread_mutex_lock(&o->lock);
    if (!o->chat) o->chat=calloc(1,sizeof(*o->chat));
    overlay_caption_config c=o->config.caption;bool ready=o->chat!=NULL;
    pthread_mutex_unlock(&o->lock);
    if (!ready) return false;
    chat_row fresh;memset(&fresh,0,sizeof(fresh));
    bool drawn=segments.count && overlay_caption_rasterize(&c,segments,&fresh);
    pthread_mutex_lock(&o->lock);struct overlay_chat *chat=o->chat;
    if (memcmp(&c,&o->config.caption,sizeof(c))) { /* Restyled meanwhile: the next beat retries. */
        pthread_mutex_unlock(&o->lock);free(fresh.pixels);return false;
    }
    if (drawn) {
        /* In place: only a caption that was not on screen fades in. */
        fresh.alpha=chat->count?chat->rows[0].alpha:0;
        fresh.y=fresh.target=c.height-(float)fresh.height;fresh.id=stamp;
        while (chat->count) overlay_chat_remove_locked(chat,chat->count-1);
        chat->rows[chat->count++]=fresh;
    } else if (chat->count) chat->rows[0].leaving=true;
    chat->stamp=stamp;
    pthread_mutex_unlock(&o->lock);return true;
}}
