/* H23: containers, codecs and stream protocols of the pinned OBS 33.0.1.
 * Rust owns the validity matrix; this file only maps an already validated
 * policy to registered libobs identifiers and rejects anything unknown. */
typedef struct {
    const char *output_id,*audio_id,*codec;
    bool rtmp;              /* patched H8 output with a joinable worker state */
} output_format;
static bool format_is(const char *value,const char *name) {return value && !strcmp(value,name);}
static bool output_format_parse(obs_data_t *p,bool stream,output_format *f) {
    /* Absent fields keep the H7/H8 meaning: H.264 + AAC, MKV or RTMP. */
    const char *codec=obs_data_get_string(p,"video_codec");
    const char *container=obs_data_get_string(p,"container");
    const char *protocol=obs_data_get_string(p,"protocol");
    const char *audio=obs_data_get_string(p,"audio_codec");
    memset(f,0,sizeof(*f));
    if(!*codec || format_is(codec,"h264"))f->codec="h264";
    else if(format_is(codec,"hevc"))f->codec="hevc";
    else if(format_is(codec,"av1"))f->codec="av1";
    else return false;
    if(!*audio || format_is(audio,"aac"))f->audio_id="ffmpeg_aac";
    else if(format_is(audio,"opus"))f->audio_id="ffmpeg_opus";
    else return false;
    if(stream) {
        if(!*protocol || format_is(protocol,"rtmp") || format_is(protocol,"rtmps")) {
            f->output_id="rtmp_output";f->rtmp=true;
        } else if(format_is(protocol,"srt"))f->output_id="ffmpeg_mpegts_muxer";
        else if(format_is(protocol,"whip"))f->output_id="whip_output";
        else return false;
    } else if(!*container || format_is(container,"mkv") || format_is(container,"mp4") || format_is(container,"mov"))
        f->output_id="ffmpeg_muxer";    /* the helper picks the muxer from the extension */
    else if(format_is(container,"hybrid_mp4"))f->output_id="mp4_output";
    else if(format_is(container,"hybrid_mov"))f->output_id="mov_output";
    else return false;
    return true;
}
static NSDictionary *output_formats_available(motive_engine *e) {
    return @{@"hevc_id":e->vt_hevc_id[0] ? @(e->vt_hevc_id):[NSNull null],
        @"av1_id":e->av1_id[0] ? @(e->av1_id):[NSNull null],
        @"hybrid_mp4":obs_get_output_flags("mp4_output") ? @YES:@NO,
        @"hybrid_mov":obs_get_output_flags("mov_output") ? @YES:@NO,
        @"srt":obs_get_output_flags("ffmpeg_mpegts_muxer") ? @YES:@NO,
        @"whip":obs_get_output_flags("whip_output") ? @YES:@NO};
}
/* OBS destroys SRT and WHIP outputs by joining their network threads; WHIP may
 * also wait for an HTTP DELETE. That never runs on the owner/UI thread: the slot
 * reports "draining" until this background release has finished. */
static void begin_network_teardown(output_slot *s) {
    capture_output_metrics(s);
    if(s->packet_observer_registered) {
        obs_output_remove_packet_callback(s->output,output_packet_observed,s);
        s->packet_observer_registered=false;
    }
    signal_handler_disconnect(obs_output_get_signal_handler(s->output),"start",output_started,s);
    signal_handler_disconnect(obs_output_get_signal_handler(s->output),"stop",output_stopped,s);
    obs_output_t *output=s->output;obs_service_t *service=s->service;
    obs_encoder_t *video=s->video_encoder,*audio=s->audio_encoder;
    s->output=NULL;s->service=NULL;s->video_encoder=NULL;s->audio_encoder=NULL;
    atomic_store(&s->teardown,true);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY,0),^{
        obs_output_release(output);
        if(service)obs_service_release(service);
        if(video)obs_encoder_release(video);
        if(audio)obs_encoder_release(audio);
        atomic_store(&s->teardown,false);
    });
}
/* Wall-clock accounting only; libobs aligns the media cut to a video frame. */
static uint64_t output_paused_ns(output_slot *s,uint64_t end) {
    return s->paused_ns+(s->pause_started_ns && end>s->pause_started_ns ? end-s->pause_started_ns:0);
}
static void output_pause_finished(output_slot *s,uint64_t end) {
    s->paused_ns=output_paused_ns(s,end);s->pause_started_ns=0;
}
/* The recording owns its encoder pair, so pausing it never touches a stream. */
bool motive_pause_output_target(motive_engine *e,unsigned target,bool pause) {
    e->error[0]=0;
    if(target!=0) {snprintf(e->error,sizeof(e->error),"OUTPUT_PAUSE_UNSUPPORTED");return false;}
    output_slot *s=&e->outputs[target];
    if(output_slot_state(s)!=1 || s->stop_requested_ns) {
        snprintf(e->error,sizeof(e->error),"OUTPUT_NOT_ACTIVE");return false;
    }
    if(!obs_output_can_pause(s->output)) {snprintf(e->error,sizeof(e->error),"OUTPUT_PAUSE_UNSUPPORTED");return false;}
    if(obs_output_paused(s->output)==pause)return true;
    if(!obs_output_pause(s->output,pause)) {
        /* A new pause is refused until the previous one has reached a frame. */
        snprintf(e->error,sizeof(e->error),"OUTPUT_PAUSE_FAILED");return false;
    }
    uint64_t now=os_gettime_ns();
    if(pause)s->pause_started_ns=now;else output_pause_finished(s,now);
    return true;
}
