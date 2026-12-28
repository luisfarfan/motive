/* Third encoder/output owner: the official OBS replay_buffer output. Encoded
 * packets stay in memory; a file exists only after an explicit save. It reuses
 * the output slot barrier but never the recording or streaming slots. */
struct replay_buffer {
    output_slot slot;
    char directory[4096];
    /* Written by OBS signal threads, read by the owner. */
    atomic_uint saving_signals,saved_signals;
    atomic_uint_fast64_t saving_ns;
    bool pending;
    unsigned saving_base,saved_base;
    uint64_t requested_ns;
    const char *save_phase,*save_failure;
};
static void replay_saving(void *data,calldata_t *cd) {
    (void)cd;struct replay_buffer *r=data;
    atomic_store(&r->saving_ns,os_gettime_ns());atomic_fetch_add(&r->saving_signals,1);
}
static void replay_saved(void *data,calldata_t *cd) {
    (void)cd;struct replay_buffer *r=data;atomic_fetch_add(&r->saved_signals,1);
}
static void replay_settle(struct replay_buffer *r,const char *failure) {
    r->pending=false;r->save_failure=failure;r->save_phase=failure ? "failed":"completed";
}
/* obs-ffmpeg signals success only. A failed mux is known when its thread has
 * finished without that signal; both proofs are observed, never assumed. */
static void replay_poll_save(struct replay_buffer *r) {
    if(!r->pending)return;
    uint64_t now=os_gettime_ns();
    if(atomic_load(&r->saved_signals)!=r->saved_base) {replay_settle(r,NULL);return;}
    if(atomic_load(&r->saving_signals)==r->saving_base) {
        if(atomic_load(&r->slot.output_stopped))replay_settle(r,"REPLAY_SAVE_CANCELLED");
        else if(now-r->requested_ns>10000000000ULL)replay_settle(r,"REPLAY_SAVE_TIMEOUT");
        return;
    }
    /* The plugin publishes the path only while no mux thread is running. It
     * starts that thread right after the signal, so leave that window alone. */
    uint64_t started=atomic_load(&r->saving_ns);
    if(now<started+1000000000ULL)return;
    calldata_t state;calldata_init(&state);
    proc_handler_call(obs_output_get_proc_handler(r->slot.output),"get_last_replay",&state);
    bool finished=calldata_string(&state,"path")!=NULL;calldata_free(&state);
    if(finished && atomic_load(&r->saved_signals)==r->saved_base)replay_settle(r,"REPLAY_SAVE_FAILED");
}
int motive_replay_state(motive_engine *e) {
    struct replay_buffer *r=e->replay;
    if(!r || !r->slot.output)return 0;
    replay_poll_save(r);
    int state=output_slot_state(&r->slot);
    /* The mux thread belongs to this output: it is not quiescent before. */
    return !state && r->pending ? 2:state;
}
static void replay_release(motive_engine *e) {
    struct replay_buffer *r=e->replay;
    if(!r)return;
    if(r->slot.output) {
        signal_handler_t *signals=obs_output_get_signal_handler(r->slot.output);
        signal_handler_disconnect(signals,"saving",replay_saving,r);
        signal_handler_disconnect(signals,"saved",replay_saved,r);
    }
    release_output_slot(&r->slot);
}
static void replay_destroy(motive_engine *e) {
    replay_release(e);free(e->replay);e->replay=NULL;
}
static bool replay_prepare_video(motive_engine *e,output_slot *s,const char *id,obs_data_t *profile) {
    obs_data_t *v=obs_encoder_defaults(id);
    if(!v)v=obs_data_create();
    obs_data_set_int(v,"bitrate",obs_data_get_int(profile,"bitrate_kbps"));obs_data_set_string(v,"rate_control","CBR");
    obs_data_set_int(v,"keyint_sec",obs_data_get_int(profile,"keyframe_seconds"));obs_data_set_string(v,"profile","high");
    if(!strcmp(id,"obs_x264")) {obs_data_set_string(v,"preset","veryfast");obs_data_set_int(v,"bf",0);}
    else obs_data_set_bool(v,"bframes",false);
    s->video_encoder=obs_video_encoder_create(id,"Motive replay video",v,NULL);obs_data_release(v);
    if(!s->video_encoder) {snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_UNAVAILABLE");return false;}
    obs_encoder_set_video(s->video_encoder,obs_get_video());
    obs_output_set_video_encoder(s->output,s->video_encoder);
    if(obs_output_initialize_encoders(s->output,0))return true;
    const char *reason=obs_output_get_last_error(s->output);
    snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_INIT_FAILED: %.420s",reason ?: "see local OBS log");
    obs_output_set_video_encoder(s->output,NULL);
    obs_encoder_release(s->video_encoder);s->video_encoder=NULL;return false;
}
/* Same encoder policy as a recording with this profile, on its own encoders. */
bool motive_replay_start(motive_engine *e,const char *directory,const char *json,uint32_t seconds,uint32_t megabytes) {
    e->error[0]=0;
    if(motive_replay_state(e)) {snprintf(e->error,sizeof(e->error),"OUTPUT_BUSY");return false;}
    replay_destroy(e);
    struct replay_buffer *r=calloc(1,sizeof(*r));
    output_slot *s=&r->slot;
    atomic_store(&s->output_stopped,true);output_trace_init(&s->packet_trace);
    snprintf(r->directory,sizeof(r->directory),"%s",directory);
    e->replay=r;
    obs_data_t *p=obs_data_create_from_json(json);
    const char *policy=obs_data_get_string(p,"encoder");
    bool automatic=p && !strcmp(policy,"auto"),vt=p && !strcmp(policy,"videotoolbox");
    if(!p || !(automatic || vt || !strcmp(policy,"x264")) || !seconds || !megabytes) {
        obs_data_release(p);snprintf(e->error,sizeof(e->error),"INVALID_PROFILE");return false;
    }
    if(vt && !e->vt_h264_id[0]) {
        obs_data_release(p);snprintf(e->error,sizeof(e->error),"ENCODER_UNAVAILABLE: %s",e->vt_unavailable_reason);return false;
    }
    begin_output_activity(s);
    obs_data_t *settings=obs_data_create();
    obs_data_set_int(settings,"max_time_sec",seconds);obs_data_set_int(settings,"max_size_mb",megabytes);
    obs_data_set_string(settings,"directory",r->directory);obs_data_set_string(settings,"extension","mkv");
    s->output=obs_output_create("replay_buffer","Motive replay",settings,NULL);obs_data_release(settings);
    if(!s->output) {
        obs_data_release(p);replay_release(e);snprintf(e->error,sizeof(e->error),"OUTPUT_UNAVAILABLE");return false;
    }
    bool hardware=(automatic || vt) && e->vt_h264_id[0];
    if(automatic && !hardware)snprintf(s->fallback_reason,sizeof(s->fallback_reason),"%s",e->vt_unavailable_reason);
    bool ready=replay_prepare_video(e,s,hardware ? e->vt_h264_id:"obs_x264",p);
    if(!ready && automatic && hardware) {
        snprintf(s->fallback_reason,sizeof(s->fallback_reason),"VIDEOTOOLBOX_INITIALIZATION_FAILED");
        e->error[0]=0;hardware=false;ready=replay_prepare_video(e,s,"obs_x264",p);
    }
    obs_data_release(p);
    if(!ready) {replay_release(e);return false;}
    obs_data_t *a=obs_data_create();obs_data_set_int(a,"bitrate",160);
    s->audio_encoder=obs_audio_encoder_create("ffmpeg_aac","Motive replay audio",a,0,NULL);obs_data_release(a);
    if(!s->audio_encoder) {replay_release(e);snprintf(e->error,sizeof(e->error),"AUDIO_ENCODER_UNAVAILABLE");return false;}
    obs_encoder_set_audio(s->audio_encoder,obs_get_audio());
    obs_output_set_audio_encoder(s->output,s->audio_encoder,0);
    signal_handler_t *signals=obs_output_get_signal_handler(s->output);
    signal_handler_connect(signals,"start",output_started,s);
    signal_handler_connect(signals,"stop",output_stopped,s);
    signal_handler_connect(signals,"saving",replay_saving,r);
    signal_handler_connect(signals,"saved",replay_saved,r);
    obs_output_add_packet_callback(s->output,output_packet_observed,s);s->packet_observer_registered=true;
    atomic_store(&s->output_stopped,false);
    if(!obs_output_start(s->output)) {
        snprintf(e->error,sizeof(e->error),"OUTPUT_START_FAILED");
        replay_release(e);atomic_store(&s->output_stopped,true);return false;
    }
    snprintf(s->selected_encoder,sizeof(s->selected_encoder),"%s",hardware ? e->vt_h264_id:"obs_x264");
    s->selected_hardware=hardware;return true;
}
void motive_replay_stop(motive_engine *e) {
    struct replay_buffer *r=e->replay;
    if(!r || !r->slot.output || atomic_load(&r->slot.output_stopped))return;
    if(!r->slot.stop_requested_ns)r->slot.stop_requested_ns=os_gettime_ns();
    obs_output_stop(r->slot.output);
}
bool motive_replay_reset(motive_engine *e) {
    if(motive_replay_state(e)) {snprintf(e->error,sizeof(e->error),"OUTPUT_BUSY");return false;}
    replay_destroy(e);return true;
}
/* `name` is a complete basename without extension, already unique. */
bool motive_replay_save(motive_engine *e,const char *name) {
    struct replay_buffer *r=e->replay;
    e->error[0]=0;
    if(motive_replay_state(e)!=1) {snprintf(e->error,sizeof(e->error),"REPLAY_NOT_ACTIVE");return false;}
    if(r->pending) {snprintf(e->error,sizeof(e->error),"REPLAY_SAVE_BUSY");return false;}
    /* The plugin reads directory and format when it saves; no save is pending. */
    obs_data_t *settings=obs_data_create();obs_data_set_string(settings,"format",name);
    obs_output_update(r->slot.output,settings);obs_data_release(settings);
    r->saving_base=atomic_load(&r->saving_signals);r->saved_base=atomic_load(&r->saved_signals);
    r->requested_ns=os_gettime_ns();r->pending=true;r->save_phase="saving";r->save_failure=NULL;
    calldata_t call;calldata_init(&call);
    bool ok=proc_handler_call(obs_output_get_proc_handler(r->slot.output),"save",&call);calldata_free(&call);
    if(!ok) {replay_settle(r,"REPLAY_SAVE_FAILED");snprintf(e->error,sizeof(e->error),"REPLAY_SAVE_FAILED");}
    return ok;
}
char *motive_replay_info(motive_engine *e) {
    int state=motive_replay_state(e);
    struct replay_buffer empty={0},*r=e->replay ?: &empty;output_slot *s=&r->slot;
    capture_output_metrics(s);
    uint64_t start=atomic_load(&s->started_ns),stop=atomic_load(&s->stopped_ns),end=stop ? stop:os_gettime_ns();
    NSDictionary *info=@{@"output":@{@"state":@(state),@"code":@(atomic_load(&s->output_code)),
        @"active_duration_ms":@(start && end>=start ? (end-start)/1000000:0),
        @"stats":@{@"output_bytes":@(s->bytes),@"output_frames":@(s->frames),
            @"output_dropped_frames":@(s->drops),@"encoded_frames":@(s->encoded_frames)},
        @"encoding":@{@"selected_id":s->selected_encoder[0] ? @(s->selected_encoder):[NSNull null],
            @"selected_hardware":@(s->selected_hardware),
            @"fallback_reason":s->fallback_reason[0] ? @(s->fallback_reason):[NSNull null]}},
        @"save_phase":r->save_phase ? @(r->save_phase):@"idle",
        @"save_failure":r->save_failure ? @(r->save_failure):[NSNull null]};
    NSData *json=[NSJSONSerialization dataWithJSONObject:info options:0 error:nil];
    return strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}
