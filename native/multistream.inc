/* H23: one production to several network destinations. Each destination owns an
 * output slot; destinations with equal settings share one encoder pair. In OBS
 * 33.0.1 an encoder feeds any number of outputs, whatever their protocol, and
 * packets are reference counted, so sharing is the official path and not a copy.
 *
 * The keeper: an encoder shuts down with its last consumer. If the only active
 * destination left while another one was still connecting, that one would join a
 * dead encoder and never receive a packet. A local null_output therefore holds
 * every pair from before the first connection until its last slot is quiescent. */
enum { MULTISTREAM_SLOTS=4, MULTISTREAM_PAIRS=8 }; /* a pair can still drain while its slot restarts */
typedef struct {
    obs_output_t *keeper;
    obs_encoder_t *video,*audio;
    const char *audio_id;
    char key[640],selected[512],fallback[128];
    bool hardware,stopping;
    unsigned video_serial,audio_serial;
} encoder_pair;
struct multistream {
    output_slot slots[MULTISTREAM_SLOTS];
    int pair_of[MULTISTREAM_SLOTS];      /* -1 once the slot no longer uses it */
    unsigned video_serial[MULTISTREAM_SLOTS],audio_serial[MULTISTREAM_SLOTS];
    encoder_pair pairs[MULTISTREAM_PAIRS];
    unsigned next_serial;
};
static struct multistream *multistream_owner(motive_engine *e) {
    if(e->multistream)return e->multistream;
    struct multistream *m=calloc(1,sizeof(*m));
    if(!m)return NULL;
    for(unsigned i=0;i<MULTISTREAM_SLOTS;i++) {
        m->pair_of[i]=-1;
        atomic_store(&m->slots[i].output_stopped,true);output_trace_init(&m->slots[i].packet_trace);
    }
    return e->multistream=m;
}
static void pair_release(encoder_pair *p) {
    if(p->keeper)obs_output_release(p->keeper);
    if(p->video)obs_encoder_release(p->video);
    if(p->audio)obs_encoder_release(p->audio);
    memset(p,0,sizeof(*p));
}
/* Same states as a slot. Also retires quiescent slots and unused pairs, so it
 * must run on the owner thread like every other output call. */
int motive_multistream_state(motive_engine *e) {
    struct multistream *m=e->multistream;
    if(!m)return 0;
    int result=0;
    bool used[MULTISTREAM_PAIRS]={0},connecting=false;
    for(unsigned i=0;i<MULTISTREAM_SLOTS;i++) {
        int state=output_slot_state(&m->slots[i]);
        if(!state) {
            if(m->slots[i].output)release_output_slot(&m->slots[i]);
            m->pair_of[i]=-1;continue;
        }
        if(m->pair_of[i]>=0)used[m->pair_of[i]]=true;
        if(state==3)connecting=true;
        else if(state==2)result=2;
        else if(!result)result=1;
    }
    for(unsigned i=0;i<MULTISTREAM_PAIRS;i++) {
        encoder_pair *p=&m->pairs[i];
        if(!p->keeper || used[i])continue;
        if(obs_output_active(p->keeper)) {
            if(!p->stopping){p->stopping=true;obs_output_stop(p->keeper);}
            result=2;
        } else pair_release(p);
    }
    return connecting ? 3:result;
}
static void multistream_destroy(motive_engine *e) {
    struct multistream *m=e->multistream;
    if(!m)return;
    for(unsigned i=0;i<MULTISTREAM_SLOTS;i++)release_output_slot(&m->slots[i]);
    for(unsigned i=0;i<MULTISTREAM_PAIRS;i++)pair_release(&m->pairs[i]);
    free(m);e->multistream=NULL;
}
static bool pair_live(const encoder_pair *p) {
    return p->keeper && !p->stopping && obs_output_active(p->keeper);
}
static encoder_pair *pair_with_video(struct multistream *m,const char *key) {
    for(unsigned i=0;i<MULTISTREAM_PAIRS;i++)
        if(pair_live(&m->pairs[i]) && !strcmp(m->pairs[i].key,key))return &m->pairs[i];
    return NULL;
}
static void pair_key(char *key,size_t size,const char *id,obs_data_t *profile) {
    snprintf(key,size,"%s|%lld|%lld|%d",id,(long long)obs_data_get_int(profile,"bitrate_kbps"),
        (long long)obs_data_get_int(profile,"keyframe_seconds"),obs_data_get_bool(profile,"frame_reordering"));
}
static bool pair_open_video(motive_engine *e,struct multistream *m,encoder_pair *p,const char *id,obs_data_t *profile,const char *codec) {
    pair_key(p->key,sizeof(p->key),id,profile);
    encoder_pair *same=pair_with_video(m,p->key);
    if(same) {
        p->video=obs_encoder_get_ref(same->video);p->video_serial=same->video_serial;
        if(!p->video) {snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_UNAVAILABLE");return false;}
        p->hardware=same->hardware;memcpy(p->selected,same->selected,sizeof(p->selected));
        obs_output_set_video_encoder(p->keeper,p->video);
        return true;
    }
    p->video=create_video_encoder(e,id,profile,codec);
    if(!p->video)return false;
    obs_output_set_video_encoder(p->keeper,p->video);
    if(!obs_output_initialize_encoders(p->keeper,0)) {
        const char *reason=obs_output_get_last_error(p->keeper);
        snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_INIT_FAILED: %.420s",reason ?: "see local OBS log");
        obs_output_set_video_encoder(p->keeper,NULL);
        obs_encoder_release(p->video);p->video=NULL;return false;
    }
    p->video_serial=++m->next_serial;snprintf(p->selected,sizeof(p->selected),"%s",id);
    return true;
}
/* The pair for this profile: an existing one when every setting matches, else a
 * new one that still shares whichever half (video or audio) is equal. */
static int pair_acquire(motive_engine *e,struct multistream *m,obs_data_t *profile,const output_format *format) {
    char fallback[128]={0},key[640];bool retry_x264,hardware;
    const char *id=choose_video_encoder(e,profile,format,&retry_x264,&hardware,fallback,sizeof(fallback));
    if(!id)return -1;
    pair_key(key,sizeof(key),id,profile);
    int free_index=-1;
    for(int i=0;i<MULTISTREAM_PAIRS;i++) {
        encoder_pair *p=&m->pairs[i];
        if(pair_live(p) && !strcmp(p->key,key) && !strcmp(p->audio_id,format->audio_id))return i;
        if(!p->keeper && free_index<0)free_index=i;
    }
    if(free_index<0) {snprintf(e->error,sizeof(e->error),"OUTPUT_BUSY");return -1;}
    encoder_pair *p=&m->pairs[free_index];
    p->audio_id=format->audio_id;p->hardware=hardware;
    p->keeper=obs_output_create("null_output","Motive shared encoder",NULL,NULL);
    if(!p->keeper) {snprintf(e->error,sizeof(e->error),"OUTPUT_UNAVAILABLE");pair_release(p);return -1;}
    bool ready=pair_open_video(e,m,p,id,profile,format->codec);
    if(!ready && retry_x264 && strncmp(e->error,"VIDEO_ENCODER_",14)==0) {
        snprintf(fallback,sizeof(fallback),"VIDEOTOOLBOX_INITIALIZATION_FAILED");
        e->error[0]=0;p->hardware=false;
        ready=pair_open_video(e,m,p,"obs_x264",profile,format->codec);
    }
    if(!ready) {pair_release(p);return -1;}
    snprintf(p->fallback,sizeof(p->fallback),"%s",fallback);
    for(unsigned i=0;i<MULTISTREAM_PAIRS && !p->audio;i++) {
        encoder_pair *other=&m->pairs[i];
        if(other==p || !pair_live(other) || strcmp(other->audio_id,p->audio_id))continue;
        p->audio=obs_encoder_get_ref(other->audio);p->audio_serial=other->audio_serial;
    }
    if(!p->audio) {
        obs_data_t *a=obs_data_create();obs_data_set_int(a,"bitrate",160);
        p->audio=obs_audio_encoder_create(p->audio_id,"Motive shared audio",a,0,NULL);obs_data_release(a);
        if(!p->audio) {pair_release(p);snprintf(e->error,sizeof(e->error),"AUDIO_ENCODER_UNAVAILABLE");return -1;}
        obs_encoder_set_audio(p->audio,obs_get_audio());p->audio_serial=++m->next_serial;
    }
    obs_output_set_audio_encoder(p->keeper,p->audio,0);
    if(!obs_output_start(p->keeper)) {
        pair_release(p);snprintf(e->error,sizeof(e->error),"VIDEO_ENCODER_START_FAILED");return -1;
    }
    return free_index;
}
/* `binding` is present only on the path the owner confirmed in the app; then the
 * service checks the whole URL against that exact Keychain binding. */
bool motive_multistream_start(motive_engine *e,unsigned index,const char *url,const char *json,const char *credential,const char *binding) {
    e->error[0]=0;
    if(index>=MULTISTREAM_SLOTS) {snprintf(e->error,sizeof(e->error),"INVALID_OUTPUT_TARGET");return false;}
    if(binding && (!credential || !*credential || !approved_service_url_matches(url,binding))) {
        snprintf(e->error,sizeof(e->error),"INVALID_DESTINATION_BINDING");return false;
    }
    struct multistream *m=multistream_owner(e);
    if(!m) {snprintf(e->error,sizeof(e->error),"OUTPUT_UNAVAILABLE");return false;}
    motive_multistream_state(e);
    output_slot *s=&m->slots[index];
    if(output_slot_state(s)) {snprintf(e->error,sizeof(e->error),"OUTPUT_BUSY");return false;}
    reset_output_slot(s,true,false);
    m->pair_of[index]=-1;m->video_serial[index]=m->audio_serial[index]=0;
    obs_data_t *p=obs_data_create_from_json(json);output_format format;
    if(!parse_profile(p,true,&format)) {
        obs_data_release(p);snprintf(e->error,sizeof(e->error),"INVALID_PROFILE");return false;
    }
    if(!obs_get_output_flags(format.output_id)) {
        obs_data_release(p);snprintf(e->error,sizeof(e->error),"SERVICE_UNAVAILABLE");return false;
    }
    begin_output_activity(s);
    int index_pair=pair_acquire(e,m,p,&format);obs_data_release(p);
    /* A pair left without slots by a failure below is retired by the next poll. */
    if(index_pair<0 || !create_encoded_output(e,s,url,&format,true,credential,binding)) {
        release_output_slot(s);return false;
    }
    encoder_pair *pair=&m->pairs[index_pair];
    s->video_encoder=obs_encoder_get_ref(pair->video);s->audio_encoder=obs_encoder_get_ref(pair->audio);
    obs_output_set_video_encoder(s->output,s->video_encoder);
    obs_output_set_audio_encoder(s->output,s->audio_encoder,0);
    atomic_store(&s->output_stopped,false);
    signal_handler_connect(obs_output_get_signal_handler(s->output),"start",output_started,s);
    signal_handler_connect(obs_output_get_signal_handler(s->output),"stop",output_stopped,s);
    obs_output_add_packet_callback(s->output,output_packet_observed,s);s->packet_observer_registered=true;
    if(!obs_output_start(s->output)) {
        snprintf(e->error,sizeof(e->error),"OUTPUT_START_FAILED");
        release_output_slot(s);atomic_store(&s->output_stopped,true);return false;
    }
    m->pair_of[index]=index_pair;
    m->video_serial[index]=pair->video_serial;m->audio_serial[index]=pair->audio_serial;
    memcpy(s->selected_encoder,pair->selected,sizeof(s->selected_encoder));
    memcpy(s->fallback_reason,pair->fallback,sizeof(s->fallback_reason));
    s->selected_hardware=pair->hardware;
    return true;
}
void motive_multistream_stop(motive_engine *e,unsigned index) {
    if(e->multistream && index<MULTISTREAM_SLOTS)stop_output_slot(&e->multistream->slots[index]);
}
bool motive_multistream_reset(motive_engine *e,unsigned index) {
    struct multistream *m=e->multistream;
    e->error[0]=0;
    if(!m)return true;
    if(index>=MULTISTREAM_SLOTS || output_slot_state(&m->slots[index])) {
        snprintf(e->error,sizeof(e->error),"OUTPUT_BUSY");return false;
    }
    reset_output_slot(&m->slots[index],true,false);
    m->pair_of[index]=-1;m->video_serial[index]=m->audio_serial[index]=0;return true;
}
char *motive_multistream_info(motive_engine *e) {
    struct multistream *m=e->multistream;
    int state=motive_multistream_state(e);
    NSMutableArray *slots=[NSMutableArray array];
    NSMutableSet *video=[NSMutableSet set],*audio=[NSMutableSet set];
    for(unsigned i=0;m && i<MULTISTREAM_SLOTS;i++) {
        output_slot *s=&m->slots[i];
        NSDictionary *info=output_slot_info(s);
        float congestion=s->output && s->rtmp_output ? obs_output_get_congestion(s->output):0;
        [slots addObject:@{@"output":info,
            /* Only RTMP measures its send queue in OBS 33.0.1. */
            @"congestion":s->output && s->rtmp_output ? @(congestion):[NSNull null],
            @"video_encoder":m->video_serial[i] ? @(m->video_serial[i]):[NSNull null],
            @"audio_encoder":m->audio_serial[i] ? @(m->audio_serial[i]):[NSNull null]}];
    }
    for(unsigned i=0;m && i<MULTISTREAM_PAIRS;i++) if(m->pairs[i].keeper) {
        [video addObject:@(m->pairs[i].video_serial)];[audio addObject:@(m->pairs[i].audio_serial)];
    }
    NSDictionary *info=@{@"state":@(state),@"slots":slots,
        @"video_encoders":@(video.count),@"audio_encoders":@(audio.count)};
    NSData *json=[NSJSONSerialization dataWithJSONObject:info options:0 error:nil];
    return strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}
