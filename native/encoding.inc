/* Official OBS VideoToolbox module; Apple API is used only for discovery.
 * No private encoder structs, custom compression session or media clock. */
static void discover_encoders(motive_engine *e) {
    CFArrayRef apple_list=NULL;
    if (e->vt_loaded) VTCopyVideoEncoderList(NULL,&apple_list);
    NSMutableDictionary *hardware=[NSMutableDictionary dictionary];
    if (apple_list) {
        for (NSDictionary *entry in (__bridge NSArray *)apple_list) {
            NSString *id=entry[(__bridge NSString *)kVTVideoEncoderList_EncoderID];
            if (id) hardware[id]=entry[(__bridge NSString *)kVTVideoEncoderList_IsHardwareAccelerated] ?: @NO;
        }
    }
    NSMutableArray *items=[NSMutableArray array];
    const char *id=NULL;
    for (size_t i=0;obs_enum_encoder_types(i,&id);i++) {
        const char *codec=obs_get_encoder_codec(id);
        if (obs_get_encoder_type(id)!=OBS_ENCODER_VIDEO || !codec) continue;
        bool h264=!strcmp(codec,"h264"),hevc=!strcmp(codec,"hevc"),av1=!strcmp(codec,"av1");
        if (!h264 && !hevc && !av1) continue;
        bool hw=[hardware[@(id)] boolValue];
        bool software_av1=!strcmp(id,"ffmpeg_svt_av1") || !strcmp(id,"ffmpeg_aom_av1");
        bool supported=hw || !strcmp(id,"obs_x264") || software_av1;
        [items addObject:@{@"id":@(id),@"name":@(obs_encoder_get_display_name(id)),
            @"codec":@(codec),@"hardware":@(hw),@"selectable":@(supported)}];
        if (hw && hevc && (!e->vt_hevc_id[0] || strcmp(id,e->vt_hevc_id)<0))
            snprintf(e->vt_hevc_id,sizeof(e->vt_hevc_id),"%s",id);
        if (software_av1 && (!e->av1_id[0] || !strcmp(id,"ffmpeg_svt_av1")))
            snprintf(e->av1_id,sizeof(e->av1_id),"%s",id);
        if (hw && h264 && (!e->vt_h264_id[0] || strcmp(id,e->vt_h264_id)<0))
            snprintf(e->vt_h264_id,sizeof(e->vt_h264_id),"%s",id);
    }
    if (apple_list) CFRelease(apple_list);
    if (!e->vt_h264_id[0] && !e->vt_unavailable_reason[0])
        snprintf(e->vt_unavailable_reason,sizeof(e->vt_unavailable_reason),"VIDEOTOOLBOX_HARDWARE_UNAVAILABLE");
    NSData *json=[NSJSONSerialization dataWithJSONObject:items options:0 error:nil];
    e->encoder_inventory=strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}

char *motive_encoding_info(motive_engine *e) {
    output_slot *s=legacy_output_slot(e);
    NSArray *available=e->encoder_inventory ? [NSJSONSerialization JSONObjectWithData:
        [@(e->encoder_inventory) dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil]:@[];
    NSDictionary *info=@{@"available":available,@"rtmp_available":@(e->rtmp_loaded),@"videotoolbox_loaded":@(e->vt_loaded),
        @"native_logs_suppressed":@(atomic_load(&protect_obs_logs)),
        @"videotoolbox_id":e->vt_h264_id[0] ? @(e->vt_h264_id):[NSNull null],
        @"unavailable_reason":e->vt_unavailable_reason[0] ? @(e->vt_unavailable_reason):[NSNull null],
        @"formats":output_formats_available(e),
        @"selected_id":s->selected_encoder[0] ? @(s->selected_encoder):[NSNull null],
        @"selected_hardware":@(s->selected_hardware),
        @"fallback_reason":s->fallback_reason[0] ? @(s->fallback_reason):[NSNull null]};
    NSData *json=[NSJSONSerialization dataWithJSONObject:info options:0 error:nil];
    return strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}

uint32_t motive_encoded_frames(motive_engine *e) {
    output_slot *s=legacy_output_slot(e);capture_output_metrics(s);return s->encoded_frames;
}
uint32_t motive_video_skipped_frames(void) { return video_output_get_skipped_frames(obs_get_video()); }

static bool create_encoded_output(motive_engine *e,output_slot *s,const char *path,const output_format *format,bool stream,const char *credential,const char *binding) {
    obs_data_t *settings=obs_data_create();
    obs_data_set_string(settings,"path",path);
    if (stream) {
        obs_data_set_int(settings,"max_shutdown_time_sec",3);
        obs_data_set_bool(settings,"dyn_bitrate",false);
    }
    s->output=obs_output_create(format->output_id,stream ? "Motive stream":"Local recording",settings,NULL);
    s->rtmp_output=format->rtmp;
    obs_data_release(settings);
    if (!s->output) {snprintf(e->error,sizeof(e->error),"OUTPUT_UNAVAILABLE");return false;}
    if (stream) {
        calldata_t state;calldata_init(&state);
        bool supported=!format->rtmp || proc_handler_call(obs_output_get_proc_handler(s->output),"get_thread_state",&state);
        calldata_free(&state);
        if (!supported) {snprintf(e->error,sizeof(e->error),"RTMP_LIFECYCLE_UNAVAILABLE");return false;}
        obs_data_t *service=obs_data_create();
        obs_data_set_string(service,"server",path);
        obs_data_set_string(service,"credential_ref",credential ?: "");
        if(binding)obs_data_set_string(service,"destination_binding",binding);
        s->service=obs_service_create(binding ? "motive_approved_service":"motive_local_service",binding ? "Approved destination":"Local receiver",service,NULL);
        obs_data_release(service);
        if (!s->service) {snprintf(e->error,sizeof(e->error),"SERVICE_UNAVAILABLE");return false;}
        obs_output_set_service(s->output,s->service);
        obs_output_set_reconnect_settings(s->output,0,1);
    }
    return true;
}
/* One H.264/HEVC/AV1 policy for every encoded output, shared or not. */
static obs_encoder_t *create_video_encoder(motive_engine *e,const char *id,obs_data_t *profile,const char *codec) {
    obs_data_t *v=obs_encoder_defaults(id);
    if (!v) v=obs_data_create();
    obs_data_set_int(v,"bitrate",obs_data_get_int(profile,"bitrate_kbps"));obs_data_set_string(v,"rate_control","CBR");
    obs_data_set_int(v,"keyint_sec",obs_data_get_int(profile,"keyframe_seconds"));obs_data_set_string(v,"profile",!strcmp(codec,"hevc") ? "main":"high");
    bool reorder=obs_data_get_bool(profile,"frame_reordering");
    if (!strcmp(id,"obs_x264")) {
        obs_data_set_string(v,"preset","veryfast");
        if (!reorder) obs_data_set_int(v,"bf",0);
    } else if (!strcmp(codec,"av1")) obs_data_set_int(v,"preset",10); /* fastest realtime */
    else obs_data_set_bool(v,"bframes",reorder);
    obs_encoder_t *encoder=obs_video_encoder_create(id,"Motive video",v,NULL);
    obs_data_release(v);
    if (!encoder) {snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_UNAVAILABLE");return NULL;}
    obs_encoder_set_video(encoder,obs_get_video());
    return encoder;
}
/* Initialize only the video encoder before attaching AAC. In OBS 33.0.1 the
 * flags argument is ignored; unattached audio encoders are skipped. This makes
 * auto fallback specific to video initialization, before a mux helper starts.
 * A disk/mux/audio error must never silently retry or overwrite a partial file. */
static bool prepare_encoded_video(motive_engine *e,output_slot *s,const char *path,const char *id,obs_data_t *profile,const output_format *format,bool stream,const char *credential,const char *binding) {
    /* Encoder initialization also overlaps the live OBS render clock. Acquire
     * before it starts; release_output closes this scope on every failure and
     * an automatic fallback enters here again with a fresh activity. */
    begin_output_activity(s);
    if (!create_encoded_output(e,s,path,format,stream,credential,binding)) return false;
    s->video_encoder=create_video_encoder(e,id,profile,format->codec);
    if (!s->video_encoder) return false;
    obs_output_set_video_encoder(s->output,s->video_encoder);
    if (!obs_output_initialize_encoders(s->output,0)) {
        const char *reason=obs_output_get_last_error(s->output);
        snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_INIT_FAILED: %.420s",reason ?: "see local OBS log");
        return false;
    }
    return true;
}

/* The registered encoder for a policy, or NULL with an explicit error. */
static const char *choose_video_encoder(motive_engine *e,obs_data_t *profile,const output_format *format,bool *retry_x264,bool *hardware,char *fallback,size_t fallback_size) {
    const char *policy=obs_data_get_string(profile,"encoder");
    bool automatic=!strcmp(policy,"auto");
    bool use_vt=strcmp(policy,"x264") && e->vt_h264_id[0];
    if (!automatic && !strcmp(policy,"videotoolbox") && !use_vt) {
        snprintf(e->error,sizeof(e->error),"ENCODER_UNAVAILABLE: %s",e->vt_unavailable_reason);
        return NULL;
    }
    if (automatic && !use_vt)
        snprintf(fallback,fallback_size,"%s",e->vt_unavailable_reason);
    const char *id=use_vt ? e->vt_h264_id:"obs_x264";
    /* HEVC and AV1 have one encoder each here. Changing the codec behind the
     * owner's back would not be a fallback, so these fail explicitly instead. */
    bool h264=!strcmp(format->codec,"h264");
    if (!h264) {
        use_vt=!strcmp(format->codec,"hevc");id=use_vt ? e->vt_hevc_id:e->av1_id;
        fallback[0]=0;
        if (!*id) {
            snprintf(e->error,sizeof(e->error),"ENCODER_UNAVAILABLE: %s",format->codec);return NULL;
        }
    }
    *hardware=use_vt;*retry_x264=h264 && automatic && use_vt;
    return id;
}

static bool start_encoded(motive_engine *e,output_slot *s,const char *path,obs_data_t *profile,const output_format *format,bool stream,const char *credential,const char *binding) {
    bool retry_x264,use_vt;
    const char *id=choose_video_encoder(e,profile,format,&retry_x264,&use_vt,s->fallback_reason,sizeof(s->fallback_reason));
    if (!id) return false;
    bool ready=prepare_encoded_video(e,s,path,id,profile,format,stream,credential,binding);
    if (!ready && retry_x264 && strncmp(e->error,"VIDEO_ENCODER_",14)==0) {
        snprintf(s->fallback_reason,sizeof(s->fallback_reason),"VIDEOTOOLBOX_INITIALIZATION_FAILED");
        release_output_slot(s);
        e->error[0]=0;use_vt=false;id="obs_x264";
        ready=prepare_encoded_video(e,s,path,id,profile,format,stream,credential,binding);
    }
    if (!ready) {release_output_slot(s);return false;}
    obs_data_t *a=obs_data_create();obs_data_set_int(a,"bitrate",160);
    s->audio_encoder=obs_audio_encoder_create(format->audio_id,"Motive audio",a,0,NULL);obs_data_release(a);
    if (!s->audio_encoder) {snprintf(e->error,sizeof(e->error),"AUDIO_ENCODER_UNAVAILABLE");release_output_slot(s);return false;}
    obs_encoder_set_audio(s->audio_encoder,obs_get_audio());
    obs_output_set_audio_encoder(s->output,s->audio_encoder,0);
    atomic_store(&s->output_stopped,false);atomic_store(&s->output_code,0);
    atomic_store(&s->output_started,false);
    s->network_output=stream;
    signal_handler_connect(obs_output_get_signal_handler(s->output),"start",output_started,s);
    signal_handler_connect(obs_output_get_signal_handler(s->output),"stop",output_stopped,s);
    obs_output_add_packet_callback(s->output,output_packet_observed,s);
    s->packet_observer_registered=true;
    if (!obs_output_start(s->output)) {
        snprintf(e->error,sizeof(e->error),"OUTPUT_START_FAILED");
        release_output_slot(s);atomic_store(&s->output_stopped,true);return false;
    }
    snprintf(s->selected_encoder,sizeof(s->selected_encoder),"%s",id);
    s->selected_hardware=use_vt;
    return true;
}

static bool parse_profile(obs_data_t *p,bool stream,output_format *format) {
    const char *encoder=obs_data_get_string(p,"encoder");
    long long bitrate=obs_data_get_int(p,"bitrate_kbps"),keyint=obs_data_get_int(p,"keyframe_seconds");
    return p && bitrate>=250 && bitrate<=20000 && keyint>=1 && keyint<=10 &&
        !strcmp(obs_data_get_string(p,"rate_control"),"cbr") &&
        (!strcmp(encoder,"auto") || !strcmp(encoder,"videotoolbox") || !strcmp(encoder,"x264")) &&
        output_format_parse(p,stream,format);
}
static bool start_profile(motive_engine *e,output_slot *s,const char *path,const char *json,bool stream,const char *credential,const char *binding) {
    obs_data_t *p=obs_data_create_from_json(json);
    output_format format;
    if (!parse_profile(p,stream,&format)) {obs_data_release(p);snprintf(e->error,sizeof(e->error),"INVALID_PROFILE");return false;}
    if (!obs_get_output_flags(format.output_id)) {
        obs_data_release(p);snprintf(e->error,sizeof(e->error),stream ? "SERVICE_UNAVAILABLE":"OUTPUT_UNAVAILABLE");return false;
    }
    bool ok=start_encoded(e,s,path,p,&format,stream,credential,binding);obs_data_release(p);return ok;
}
