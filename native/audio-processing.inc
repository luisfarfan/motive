/* H23 — per-input processing on top of the H10 mixer.
 *
 * Rust validates a typed request and sends it whole. This file maps a closed
 * table of kinds onto the official OBS audio filters and never forwards a
 * caller-chosen plugin id or settings key. libobs still owns all DSP: the only
 * Motive code on the audio thread is a pass-through probe that measures the
 * block it is handed, used for per-filter levels and gain reduction.
 *
 * libobs order for one input: resample, balance, mono downmix, FILTERS, sync
 * offset, then (at mix time) fader, mute and track routing. Filters therefore
 * sit before the fader and before both existing meters.
 *
 * obs_source_filter_add inserts at index 0 and the audio path walks the array
 * from the end, so filters run in the order they were added. A structural
 * change (add, remove, reorder) unlinks and re-adds the retained filter
 * objects on the owner thread; a setting or bypass change updates in place.
 */
#define AUDIO_CHAIN_MAX 8
typedef struct {
    pthread_mutex_t lock;
    float peak[2],rms[2];
    uint64_t seen_ns;
} audio_probe;
typedef struct {
    char id[32],kind[24],sidechain[64];
    obs_source_t *filter;
    float output_gain_db;
    bool reduces_gain,enabled;
    uint64_t sidechain_epoch;
} audio_chain_entry;
// libobs re-places buffered audio for a new sync offset only when the offset
// the previous packet carried was non-zero (obs-source.c, last_sync_offset): a
// change made from 0 while audio flows is silently ignored until the source's
// timing resets. Motive therefore keeps the native offset biased by 1 ns (never
// 0, far below one sample) and applies changes from the audio thread: arm with
// 1 ns, let one packet carry it, then set the requested value.
static void audio_sync_step(audio_input *a,obs_source_t *source) {
    int64_t want=atomic_load_explicit(&a->sync_want,memory_order_relaxed);
    if(!want)return;
    int64_t current=obs_source_get_sync_offset(source);
    if(current!=want)obs_source_set_sync_offset(source,current?want:1);
}
typedef struct audio_chain {
    audio_chain_entry entries[AUDIO_CHAIN_MAX];
    size_t count;
    obs_source_t *probes[AUDIO_CHAIN_MAX+1];
    bool applied;
} audio_chain;
static const struct {const char *kind,*obs_id,*fallback_id;} audio_filter_table[]={
    {"noise_suppression","noise_suppress_filter_v2","noise_suppress_filter"},
    {"noise_gate","noise_gate_filter",NULL},
    {"compressor","compressor_filter",NULL},
    {"limiter","limiter_filter",NULL},
    {"expander","expander_filter",NULL},
    {"gain","gain_filter",NULL},
    {"three_band_eq","basic_eq_filter",NULL},
    {"invert_polarity","invert_polarity_filter",NULL},
};
/* Bumped whenever a source identity may have changed under a sidechain name:
 * the OBS compressor keeps a weak reference and only looks a name up again
 * after the setting changes, so stale bindings are reset explicitly. */
static uint64_t audio_sidechain_epoch=1;
static bool audio_filters_loaded;

static const char *probe_name(void *unused) {(void)unused;return "Motive level probe";}
static void *probe_create(obs_data_t *settings,obs_source_t *source) {
    (void)settings;(void)source;audio_probe *probe=calloc(1,sizeof(*probe));
    if(probe)pthread_mutex_init(&probe->lock,NULL);
    return probe;
}
static void probe_destroy(void *data) {
    audio_probe *probe=data;pthread_mutex_destroy(&probe->lock);free(probe);
}
static struct obs_audio_data *probe_filter(void *data,struct obs_audio_data *audio) {
    audio_probe *probe=data;
    if(!audio || !audio->frames)return audio;
    // Bounded like the H10 trace; the samples are read, never written.
    uint32_t frames=audio->frames<8192?audio->frames:8192;
    float peak[2]={0},rms[2]={0};
    for(unsigned c=0;c<2;c++) if(audio->data[c]) {
        const float *samples=(const float *)audio->data[c];double sum=0;
        for(uint32_t i=0;i<frames;i++) {
            float v=samples[i];if(!isfinite(v))continue;
            peak[c]=fmaxf(peak[c],fabsf(v));sum+=(double)v*v;
        }
        rms[c]=(float)sqrt(sum/frames);
    }
    pthread_mutex_lock(&probe->lock);
    memcpy(probe->peak,peak,sizeof(peak));memcpy(probe->rms,rms,sizeof(rms));
    probe->seen_ns=os_gettime_ns();
    pthread_mutex_unlock(&probe->lock);
    return audio;
}
static struct obs_source_info probe_info={.id="motive_audio_probe",.type=OBS_SOURCE_TYPE_FILTER,
    .output_flags=OBS_SOURCE_AUDIO,.get_name=probe_name,.create=probe_create,.destroy=probe_destroy,
    .filter_audio=probe_filter};

/* obs-filters is optional: without it the mixer keeps working and every
 * filter request fails with AUDIO_FILTERS_UNAVAILABLE. Another module list
 * may already have loaded it, so check the registry first. */
static void audio_processing_start(motive_engine *e) {
    obs_register_source(&probe_info);
    if(!obs_get_source_output_flags("gain_filter")) {
        char previous[sizeof(e->error)];memcpy(previous,e->error,sizeof(previous));
        load_module(e,"obs-filters");
        memcpy(e->error,previous,sizeof(previous));
    }
    audio_filters_loaded=obs_get_source_output_flags("gain_filter")!=0;
}

static void chain_unlink(audio_input *a) {
    audio_chain *chain=a->chain;
    for(size_t i=0;i<chain->count;i++)
        if(chain->entries[i].filter)obs_source_filter_remove(a->source,chain->entries[i].filter);
    for(size_t i=0;i<=AUDIO_CHAIN_MAX;i++)
        if(chain->probes[i])obs_source_filter_remove(a->source,chain->probes[i]);
}
/* Called with the capture source still alive, before it is released. */
static void audio_chain_release(audio_input *a) {
    audio_chain *chain=a->chain;if(!chain)return;
    if(a->source)chain_unlink(a);
    for(size_t i=0;i<chain->count;i++)if(chain->entries[i].filter)obs_source_release(chain->entries[i].filter);
    for(size_t i=0;i<=AUDIO_CHAIN_MAX;i++)if(chain->probes[i])obs_source_release(chain->probes[i]);
    memset(chain,0,sizeof(*chain));
}
static bool chain_number(NSDictionary *settings,NSString *key,double *value) {
    id number=settings[key];
    if(![number isKindOfClass:NSNumber.class] || !isfinite([number doubleValue]))return false;
    *value=[number doubleValue];return true;
}
/* The only place OBS setting keys are written. Unknown kinds and mistyped
 * values fail; extra keys in the request are ignored, never forwarded. */
static obs_data_t *chain_settings(motive_engine *e,const char *kind,NSDictionary *settings,
                                  bool bind_sidechain,char sidechain[64]) {
    obs_data_t *data=obs_data_create();bool ok=[settings isKindOfClass:NSDictionary.class];double v;
#define CHAIN_DOUBLE(key) do {if(ok && chain_number(settings,@key,&v))obs_data_set_double(data,key,v);else ok=false;} while(0)
#define CHAIN_INT(key) do {if(ok && chain_number(settings,@key,&v))obs_data_set_int(data,key,(long long)llround(v));else ok=false;} while(0)
    sidechain[0]=0;
    if(!strcmp(kind,"gain")) {
        CHAIN_DOUBLE("db");
    } else if(!strcmp(kind,"three_band_eq")) {
        CHAIN_DOUBLE("low");CHAIN_DOUBLE("mid");CHAIN_DOUBLE("high");
    } else if(!strcmp(kind,"limiter")) {
        CHAIN_DOUBLE("threshold");CHAIN_INT("release_time");
    } else if(!strcmp(kind,"noise_gate")) {
        CHAIN_DOUBLE("open_threshold");CHAIN_DOUBLE("close_threshold");
        CHAIN_INT("attack_time");CHAIN_INT("hold_time");CHAIN_INT("release_time");
    } else if(!strcmp(kind,"compressor")) {
        CHAIN_DOUBLE("ratio");CHAIN_DOUBLE("threshold");CHAIN_INT("attack_time");
        CHAIN_INT("release_time");CHAIN_DOUBLE("output_gain");
        const char *name="none";
        id target=ok?settings[@"sidechain_input"]:nil;
        if([target isKindOfClass:NSString.class] && [target length]<64) {
            snprintf(sidechain,64,"%s",[target UTF8String]);
            // The key is addressed by mixer id; OBS finds it by its source name.
            audio_input *key=audio_find(e,sidechain);
            if(bind_sidechain && key && key->source)name=obs_source_get_name(key->source);
        } else if(target && target!=NSNull.null) ok=false;
        obs_data_set_string(data,"sidechain_source",name);
    } else if(!strcmp(kind,"expander")) {
        CHAIN_DOUBLE("ratio");CHAIN_DOUBLE("threshold");CHAIN_INT("attack_time");
        CHAIN_INT("release_time");CHAIN_DOUBLE("output_gain");
        id detector=ok?settings[@"detector"]:nil;
        if([detector isEqual:@"RMS"] || [detector isEqual:@"peak"])
            obs_data_set_string(data,"detector",[detector UTF8String]);
        else ok=false;
        obs_data_set_string(data,"presets","expander");
    } else if(!strcmp(kind,"noise_suppression")) {
        id method=ok?settings[@"method"]:nil;
        if([method isEqual:@"rnnoise"] || [method isEqual:@"speex"])
            obs_data_set_string(data,"method",[method UTF8String]);
        else ok=false;
        CHAIN_INT("suppress_level");
    } else if(strcmp(kind,"invert_polarity")) ok=false;
#undef CHAIN_DOUBLE
#undef CHAIN_INT
    if(!ok) {obs_data_release(data);return NULL;}
    return data;
}
static bool chain_fail(motive_engine *e,audio_input *a,const char *code) {
    a->chain->applied=false;snprintf(e->error,sizeof(e->error),"%s",code);return false;
}
/* Makes the native input match a->processing. On failure the previous chain
 * keeps running untouched and `applied` reports false. */
static bool audio_processing_apply(motive_engine *e,audio_input *a) {
    if(!a->source || !a->chain)return true;
    audio_chain *chain=a->chain;
    NSDictionary *request=nil;
    if(a->processing) {
        NSData *json=[NSData dataWithBytesNoCopy:a->processing length:strlen(a->processing) freeWhenDone:NO];
        request=[NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
        if(![request isKindOfClass:NSDictionary.class])return chain_fail(e,a,"INVALID_AUDIO_PROCESSING");
    }
    NSArray *filters=[request[@"filters"] isKindOfClass:NSArray.class]?request[@"filters"]:@[];
    if(filters.count>AUDIO_CHAIN_MAX)return chain_fail(e,a,"AUDIO_FILTER_LIMIT");
    if(filters.count && !audio_filters_loaded)return chain_fail(e,a,"AUDIO_FILTERS_UNAVAILABLE");

    audio_chain_entry next[AUDIO_CHAIN_MAX]={0};bool reused[AUDIO_CHAIN_MAX]={0},created[AUDIO_CHAIN_MAX]={0};
    bool structural=filters.count!=chain->count;const char *failure=NULL;
    for(size_t i=0;i<filters.count && !failure;i++) {
        NSDictionary *filter=filters[i];
        NSString *id=[filter isKindOfClass:NSDictionary.class]?filter[@"id"]:nil,*kind=id?filter[@"kind"]:nil;
        if(![id isKindOfClass:NSString.class] || ![kind isKindOfClass:NSString.class] ||
           id.length<1 || id.length>=sizeof(next[i].id) || kind.length>=sizeof(next[i].kind)) {
            failure="INVALID_AUDIO_PROCESSING";break;
        }
        const char *obs_id=NULL,*fallback_id=NULL;
        for(size_t k=0;k<sizeof(audio_filter_table)/sizeof(audio_filter_table[0]);k++)
            if(!strcmp(audio_filter_table[k].kind,kind.UTF8String)) {
                obs_id=audio_filter_table[k].obs_id;fallback_id=audio_filter_table[k].fallback_id;
            }
        if(!obs_id) {failure="AUDIO_FILTER_KIND_UNSUPPORTED";break;}
        audio_chain_entry *entry=&next[i];
        for(size_t k=0;k<chain->count;k++)
            if(!reused[k] && !strcmp(chain->entries[k].id,id.UTF8String) && !strcmp(chain->entries[k].kind,kind.UTF8String)) {
                *entry=chain->entries[k];reused[k]=true;if(k!=i)structural=true;break;
            }
        snprintf(entry->id,sizeof(entry->id),"%s",id.UTF8String);
        snprintf(entry->kind,sizeof(entry->kind),"%s",kind.UTF8String);
        entry->output_gain_db=[filter[@"output_gain_db"] isKindOfClass:NSNumber.class]?[filter[@"output_gain_db"] floatValue]:0;
        entry->reduces_gain=[filter[@"reduces_gain"] isKindOfClass:NSNumber.class] && [filter[@"reduces_gain"] boolValue];
        entry->enabled=![filter[@"enabled"] isKindOfClass:NSNumber.class] || [filter[@"enabled"] boolValue];
        char sidechain[64];
        // Validates this filter's settings before anything is changed.
        obs_data_t *settings=chain_settings(e,entry->kind,filter[@"settings"],false,sidechain);
        if(!settings) {failure="INVALID_AUDIO_PROCESSING";break;}
        if(!entry->filter) {
            structural=true;created[i]=true;
            entry->filter=obs_source_create_private(obs_id,entry->id,settings);
            if((!entry->filter || obs_obj_invalid(entry->filter)) && fallback_id) {
                if(entry->filter)obs_source_release(entry->filter);
                entry->filter=obs_source_create_private(fallback_id,entry->id,settings);
            }
            if(!entry->filter || obs_obj_invalid(entry->filter))failure="AUDIO_FILTER_CREATE_FAILED";
        }
        obs_data_release(settings);
    }
    size_t probes=filters.count?filters.count+1:0;
    obs_source_t *new_probes[AUDIO_CHAIN_MAX+1]={0};
    for(size_t i=0;i<probes && !failure;i++) if(!chain->probes[i]) {
        new_probes[i]=obs_source_create_private("motive_audio_probe","probe",NULL);
        if(!new_probes[i] || obs_obj_invalid(new_probes[i]))failure="AUDIO_FILTER_CREATE_FAILED";
    }
    if(failure) {
        for(size_t i=0;i<AUDIO_CHAIN_MAX;i++)if(created[i] && next[i].filter)obs_source_release(next[i].filter);
        for(size_t i=0;i<=AUDIO_CHAIN_MAX;i++)if(new_probes[i])obs_source_release(new_probes[i]);
        return chain_fail(e,a,failure);
    }
    if(structural) {
        chain_unlink(a);
        for(size_t k=0;k<chain->count;k++)if(!reused[k] && chain->entries[k].filter)obs_source_release(chain->entries[k].filter);
        for(size_t i=0;i<=AUDIO_CHAIN_MAX;i++) {
            if(i<probes) {if(new_probes[i])chain->probes[i]=new_probes[i];}
            else if(chain->probes[i]) {obs_source_release(chain->probes[i]);chain->probes[i]=NULL;}
        }
        for(size_t i=0;i<filters.count;i++) {
            obs_source_filter_add(a->source,chain->probes[i]);
            obs_source_filter_add(a->source,next[i].filter);
        }
        if(probes)obs_source_filter_add(a->source,chain->probes[filters.count]);
    }
    memset(chain->entries,0,sizeof(chain->entries));
    memcpy(chain->entries,next,sizeof(next[0])*filters.count);chain->count=filters.count;
    for(size_t i=0;i<chain->count;i++) {
        audio_chain_entry *entry=&chain->entries[i];char sidechain[64];
        obs_data_t *settings=chain_settings(e,entry->kind,filters[i][@"settings"],true,sidechain);
        if(sidechain[0] && (strcmp(sidechain,entry->sidechain) || entry->sidechain_epoch!=audio_sidechain_epoch)) {
            // Drop any weak reference to a previous key before naming the new one.
            obs_data_t *unbound=chain_settings(e,entry->kind,filters[i][@"settings"],false,sidechain);
            obs_source_update(entry->filter,unbound);obs_data_release(unbound);
        }
        snprintf(entry->sidechain,sizeof(entry->sidechain),"%s",sidechain);
        entry->sidechain_epoch=audio_sidechain_epoch;
        obs_source_update(entry->filter,settings);obs_data_release(settings);
        obs_source_set_enabled(entry->filter,entry->enabled);
    }
    id offset=request[@"sync_offset_ns"],mono=request[@"mono"],balance=request[@"balance"];
    id monitoring=request[@"monitoring"],mixers=request[@"mixers"];
    int64_t offset_ns=[offset isKindOfClass:NSNumber.class]?[offset longLongValue]:0;
    atomic_store_explicit(&a->sync_want,(offset_ns<0?0:offset_ns)+1,memory_order_relaxed);
    uint32_t flags=obs_source_get_flags(a->source)&~(uint32_t)OBS_SOURCE_FLAG_FORCE_MONO;
    if([mono isKindOfClass:NSNumber.class] && [mono boolValue])flags|=OBS_SOURCE_FLAG_FORCE_MONO;
    obs_source_set_flags(a->source,flags);
    float pan=[balance isKindOfClass:NSNumber.class]?[balance floatValue]:0.5f;
    obs_source_set_balance_value(a->source,isfinite(pan)?fminf(fmaxf(pan,0),1):0.5f);
    obs_source_set_monitoring_enabled(a->source,[monitoring isKindOfClass:NSNumber.class] &&
        [monitoring boolValue] && obs_audio_monitoring_available());
    obs_source_set_audio_mixers(a->source,[mixers isKindOfClass:NSNumber.class]?[mixers unsignedIntValue]&0x3f:1);
    chain->applied=true;
    return true;
}
/* A capture was created or re-created: build its chain and let every other
 * input re-resolve a sidechain that may point at the new source. */
static void audio_processing_attached(motive_engine *e,audio_input *a) {
    char previous[sizeof(e->error)];memcpy(previous,e->error,sizeof(previous));
    audio_sidechain_epoch++;
    for(size_t i=0;i<8;i++)if(e->audio_inputs[i] && e->audio_inputs[i]!=a)audio_processing_apply(e,e->audio_inputs[i]);
    audio_processing_apply(e,a);
    memcpy(e->error,previous,sizeof(previous));
}
bool motive_audio_processing(motive_engine *e,const char *id,const char *request) {
    audio_input *a=audio_find(e,id);
    if(!a) {snprintf(e->error,sizeof(e->error),"AUDIO_INPUT_NOT_FOUND");return false;}
    if(!request || strlen(request)>65536) {snprintf(e->error,sizeof(e->error),"INVALID_AUDIO_PROCESSING");return false;}
    // The request is the desired state: it is kept even without a capture or
    // after a failed build, so the next reconnect retries exactly this chain.
    char *copy=strdup(request);if(!copy) {snprintf(e->error,sizeof(e->error),"INVALID_AUDIO_PROCESSING");return false;}
    free(a->processing);a->processing=copy;
    return audio_processing_apply(e,a);
}
static id probe_db(float value) {return value>0 && isfinite(value)?@(20*log10f(value)):[NSNull null];}
static id audio_processing_json(audio_input *a) {
    if(!a->source || !a->chain)return NSNull.null;
    audio_chain *chain=a->chain;uint64_t now=os_gettime_ns();
    NSMutableArray *filters=[NSMutableArray arrayWithCapacity:chain->count];
    for(size_t i=0;i<chain->count;i++) {
        audio_chain_entry *entry=&chain->entries[i];
        float peak[2][2]={{0}},rms[2][2]={{0}};uint64_t seen[2]={0};
        for(unsigned side=0;side<2;side++) {
            audio_probe *probe=chain->probes[i+side]?obs_obj_get_data(chain->probes[i+side]):NULL;
            if(!probe)continue;
            pthread_mutex_lock(&probe->lock);
            memcpy(peak[side],probe->peak,sizeof(peak[side]));memcpy(rms[side],probe->rms,sizeof(rms[side]));
            seen[side]=probe->seen_ns;
            pthread_mutex_unlock(&probe->lock);
        }
        bool stale=!seen[0] || now-seen[0]>=1000000000ULL;
        if(stale) {memset(peak,0,sizeof(peak));memset(rms,0,sizeof(rms));}
        float in=fmaxf(rms[0][0],rms[0][1]),out=fmaxf(rms[1][0],rms[1][1]);
        id reduction=NSNull.null;
        if(entry->reduces_gain && entry->enabled && !stale && in>0) {
            // 120 dB stands for "output is digital silence" (a closed gate).
            float db=out>0?20*log10f(in)+entry->output_gain_db-20*log10f(out):120;
            reduction=@(fminf(fmaxf(db,0),120));
        }
        [filters addObject:@{@"id":@(entry->id),@"kind":@(entry->kind),@"stale":@(stale),
            @"input_peak_dbfs":@[probe_db(peak[0][0]),probe_db(peak[0][1])],
            @"output_peak_dbfs":@[probe_db(peak[1][0]),probe_db(peak[1][1])],
            @"input_rms_dbfs":@[probe_db(rms[0][0]),probe_db(rms[0][1])],
            @"output_rms_dbfs":@[probe_db(rms[1][0]),probe_db(rms[1][1])],
            @"gain_reduction_db":reduction}];
    }
    int64_t sync=obs_source_get_sync_offset(a->source);
    return @{@"applied":@(chain->applied),@"monitoring":@(obs_source_get_monitoring_enabled(a->source)),
        @"mixers":@(obs_source_get_audio_mixers(a->source)),@"sync_offset_ns":@(sync>0?sync-1:0),@"filters":filters};
}
static bool monitoring_device_found(void *data,const char *name,const char *id) {
    if(name && id)[(__bridge NSMutableArray *)data addObject:@{@"id":@(id),@"name":@(name)}];
    return true;
}
/* Output devices only. Enumerating plays nothing and changes nothing. */
char *motive_audio_monitoring_devices(motive_engine *e) {
    (void)e;NSMutableArray *devices=[NSMutableArray array];
    bool available=obs_audio_monitoring_available();
    const char *name=NULL,*device=NULL;id current=NSNull.null;
    if(available) {
        obs_enum_audio_monitoring_devices(monitoring_device_found,(__bridge void *)devices);
        obs_get_audio_monitoring_device(&name,&device);
        if(device)current=@{@"id":@(device),@"name":name?@(name):@""};
    }
    NSDictionary *state=@{@"available":@(available),@"devices":devices,@"current":current};
    NSData *json=[NSJSONSerialization dataWithJSONObject:state options:0 error:nil];
    return strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}
bool motive_audio_set_monitoring_device(motive_engine *e,const char *name,const char *id) {
    if(!name || !id || !*name || !*id || strlen(name)>=512 || strlen(id)>=512) {
        snprintf(e->error,sizeof(e->error),"INVALID_AUDIO_MONITORING_DEVICE");return false;
    }
    if(!obs_audio_monitoring_available()) {
        // Keeping the default on a build without monitoring is not an error.
        if(!strcmp(id,"default"))return true;
        snprintf(e->error,sizeof(e->error),"AUDIO_MONITORING_UNAVAILABLE");return false;
    }
    if(!obs_set_audio_monitoring_device(name,id)) {
        snprintf(e->error,sizeof(e->error),"AUDIO_MONITORING_DEVICE_UNAVAILABLE");return false;
    }
    return true;
}
