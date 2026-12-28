/* Official OBS transition sources, one per kind. Settings are never updated in
 * place: OBS defers an update to the next tick, and a stinger replaces its media
 * source inside that update. A fresh source is loaded, confirmed ready and only
 * then exchanged for the old one, so a failure leaves the previous one intact. */
static const char *const transition_ids[TRANSITION_KINDS]={"cut_transition","fade_transition","slide_transition",
    "swipe_transition","fade_to_color_transition","wipe_transition","obs_stinger_transition"};
static const char *const transition_kinds[TRANSITION_KINDS]={"cut","fade","slide","swipe","fade_to_color","luma_wipe","stinger"};

static void transition_stopped(void *data,calldata_t *cd) {
    (void)cd;transition_events *events=data;atomic_fetch_add(&events->stops,1);
}
static void transition_media_find(obs_source_t *parent,obs_source_t *child,void *param) {
    (void)parent;obs_source_t **media=param;const char *id=obs_source_get_unversioned_id(child);
    if(!*media && id && !strcmp(id,"ffmpeg_source")) *media=obs_source_get_ref(child);
}
/* Length of a stinger's media in ms, or 0 while OBS is still opening it. Also
 * keeps its sound out of the mix: Motive's program audio has one owner. */
static unsigned transition_media_ms(obs_source_t *transition) {
    obs_source_t *media=NULL;obs_source_enum_full_tree(transition,transition_media_find,&media);
    if(!media) return 0;
    obs_source_set_muted(media,true);obs_source_set_audio_mixers(media,0);
    obs_source_set_monitoring_type(media,OBS_MONITORING_TYPE_NONE);
    calldata_t cd={0};proc_handler_call(obs_source_get_proc_handler(media),"get_duration",&cd);
    long long ns=calldata_int(&cd,"duration");calldata_free(&cd);obs_source_release(media);
    return ns>0 && ns<=61000000000LL ? (unsigned)(ns/1000000) : 0;
}
static obs_source_t *transition_create(motive_engine *e,unsigned kind,const char *settings) {
    obs_data_t *data=settings ? obs_data_create_from_json(settings):NULL;
    char name[64];snprintf(name,sizeof(name),"Motive %s",transition_kinds[kind]);
    obs_source_t *source=obs_source_create_private(transition_ids[kind],name,data);
    obs_data_release(data);
    if(source && obs_obj_invalid(source)) {obs_source_release(source);source=NULL;}
    if(source) signal_handler_connect(obs_source_get_signal_handler(source),"transition_stop",transition_stopped,&e->transition_events[kind]);
    return source;
}
static void transition_discard(motive_engine *e,unsigned kind,obs_source_t *source) {
    if(!source) return;
    signal_handler_disconnect(obs_source_get_signal_handler(source),"transition_stop",transition_stopped,&e->transition_events[kind]);
    obs_transition_clear(source);obs_source_release(source);
}
/* Exchange using the official reference/texture transfer when it is on air. */
static void transition_install(motive_engine *e,unsigned kind,obs_source_t *fresh) {
    obs_source_t *old=e->transitions[kind];
    if(old && e->transition_index==kind) {
        obs_transition_set_size(fresh,e->width,e->height);
        obs_transition_swap_begin(fresh,old);obs_set_output_source(0,fresh);obs_transition_swap_end(fresh,old);
    }
    e->transitions[kind]=fresh;transition_discard(e,kind,old);
}
/* OBS stamps the frame time before ticking sources, so two frames after the
 * creation at least one complete tick has applied the deferred settings. A base
 * of 0 marks a source that needs no wait. */
static bool transition_ready(motive_engine *e,unsigned kind,obs_source_t *source) {
    uint64_t base=e->transition_frame[kind];
    if(base && obs_get_video_frame_time()<base+2*(1000000000ULL/e->fps)) return false;
    if(kind==TRANSITION_STINGER && !transition_media_ms(source)) return false;
    e->transition_frame[kind]=0;return true;
}
/* A cancelled stinger keeps playing its media internally (obs_transition_set
 * does not reach its stop hook) and would skip its next start. Replace it. */
static void transition_renew(motive_engine *e,unsigned kind) {
    obs_source_t *fresh=transition_create(e,kind,e->transition_settings[kind]);
    if(fresh) {transition_install(e,kind,fresh);e->transition_frame[kind]=obs_get_video_frame_time();return;}
    scene_transition_kind(e,0);
    transition_discard(e,kind,e->transitions[kind]);e->transitions[kind]=NULL;
    free(e->transition_settings[kind]);e->transition_settings[kind]=NULL;
}
bool motive_prepare_transition(motive_engine *e,unsigned kind,const char *settings) {
    e->error[0]=0;
    if(kind>=TRANSITION_KINDS || !settings) {snprintf(e->error,sizeof(e->error),"INVALID_TRANSITION");return false;}
    if(scene_busy(e)) {snprintf(e->error,sizeof(e->error),"TRANSITION_BUSY");return false;}
    if(kind<2) return e->transitions[kind]!=NULL || scene_controls_init(e); // Cut and Fade have no settings.
    if(e->transitions[kind] && e->transition_settings[kind] && !strcmp(e->transition_settings[kind],settings)) return true;
    obs_source_t *fresh=transition_create(e,kind,settings);
    if(!fresh) {snprintf(e->error,sizeof(e->error),"TRANSITION_UNAVAILABLE");return false;}
    // Bounded wait on the control owner: normally two video ticks. Rendering
    // and encoding continue on their own threads meanwhile.
    e->transition_frame[kind]=obs_get_video_frame_time();
    uint64_t deadline=os_gettime_ns()+(kind==TRANSITION_STINGER ? 2000000000ULL:500000000ULL);
    bool ready;
    while(!(ready=transition_ready(e,kind,fresh)) && os_gettime_ns()<deadline) os_sleep_ms(5);
    if(!ready) {
        transition_discard(e,kind,fresh);e->transition_frame[kind]=0; // The old source was already ready.
        snprintf(e->error,sizeof(e->error),"%s",kind==TRANSITION_STINGER ? "STINGER_NOT_READY":"TRANSITION_NOT_READY");return false;
    }
    transition_install(e,kind,fresh);
    free(e->transition_settings[kind]);e->transition_settings[kind]=strdup(settings);
    return true;
}
