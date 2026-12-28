/* H23 video filters. Rust owns the typed chain and builds every setting; this
 * bridge only accepts the closed list of filter types below and reconciles
 * libobs with it. Staging creates every new filter before anything attached
 * changes, so a rejected chain leaves the source exactly as it was.
 * Order: chain index 0 is applied first. libobs renders filters[0] last, so
 * the chain is stored reversed and the camera frame monitor (an async filter
 * that only observes frames) stays behind the user filters. */
static const char *const video_filter_types[]={"chroma_key_filter_v2","color_key_filter_v2",
    "luma_key_filter_v2","crop_filter","color_filter_v2","clut_filter","mask_filter_v2",
    "sharpness_filter_v2","scroll_filter","scale_filter","gpu_delay","motive_blur_filter",
    "motive_segmentation_filter","motive_backdrop_filter"};
#define VIDEO_FILTER_TYPES (sizeof(video_filter_types)/sizeof(video_filter_types[0]))
static bool video_filter_type_allowed(const char *type) {
    for(size_t i=0;i<VIDEO_FILTER_TYPES;i++) if(!strcmp(video_filter_types[i],type))return true;
    return false;
}
static bool video_filter_registered(const char *type) {return obs_get_source_output_flags(type)!=0;}

/* Motive's own blur: separable Gaussian, two passes, fixed tap count. The tap
 * spacing scales with the radius; sampling is bilinear. Colours stay
 * premultiplied as libobs hands them to filters. */
#define BLUR_PAIRS 12
typedef struct {
    obs_source_t *context;gs_effect_t *effect;gs_texrender_t *pass;
    gs_eparam_t *image,*step;atomic_uint radius_milli;
} blur_filter;
static const char *blur_name(void *unused) {(void)unused;return "Motive blur";}
static char *blur_effect_text(void) {
    // Gaussian over [-1,1] with sigma 0.4, sampled at BLUR_PAIRS points per side.
    float weights[BLUR_PAIRS+1],total=0;
    for(int i=0;i<=BLUR_PAIRS;i++) {
        float t=(float)i/BLUR_PAIRS;weights[i]=expf(-(t*t)/(2*0.4f*0.4f));total+=i?2*weights[i]:weights[i];
    }
    size_t size=4096+BLUR_PAIRS*256;char *text=malloc(size);size_t used=0;
    used+=snprintf(text+used,size-used,
        "uniform float4x4 ViewProj;\nuniform texture2d image;\nuniform float2 blur_step;\n"
        "sampler_state blurSampler {\n\tFilter = Linear;\n\tAddressU = Clamp;\n\tAddressV = Clamp;\n};\n"
        "struct VertData {\n\tfloat4 pos : POSITION;\n\tfloat2 uv : TEXCOORD0;\n};\n"
        "VertData VSDefault(VertData v_in)\n{\n\tVertData vert_out;\n"
        "\tvert_out.pos = mul(float4(v_in.pos.xyz, 1.0), ViewProj);\n\tvert_out.uv = v_in.uv;\n\treturn vert_out;\n}\n"
        "float4 PSBlur(VertData v_in) : TARGET\n{\n"
        "\tfloat4 color = image.Sample(blurSampler, v_in.uv) * %.8f;\n",weights[0]/total);
    for(int i=1;i<=BLUR_PAIRS;i++)
        used+=snprintf(text+used,size-used,
            "\tcolor += (image.Sample(blurSampler, v_in.uv + blur_step * %d.0) + image.Sample(blurSampler, v_in.uv - blur_step * %d.0)) * %.8f;\n",
            i,i,weights[i]/total);
    snprintf(text+used,size-used,
        "\treturn color;\n}\n"
        "technique Draw\n{\n\tpass\n\t{\n\t\tvertex_shader = VSDefault(v_in);\n\t\tpixel_shader = PSBlur(v_in);\n\t}\n}\n");
    return text;
}
static void blur_update(void *data,obs_data_t *settings) {
    blur_filter *f=data;double radius=obs_data_get_double(settings,"radius");
    if(!(radius>=0))radius=0;
    if(radius>64)radius=64;
    atomic_store(&f->radius_milli,(unsigned)(radius*1000));
}
static void blur_destroy(void *data) {
    blur_filter *f=data;
    obs_enter_graphics();gs_effect_destroy(f->effect);gs_texrender_destroy(f->pass);obs_leave_graphics();
    free(f);
}
static void *blur_create(obs_data_t *settings,obs_source_t *context) {
    blur_filter *f=calloc(1,sizeof(*f));f->context=context;atomic_init(&f->radius_milli,0);
    char *text=blur_effect_text(),*failure=NULL;
    obs_enter_graphics();
    f->effect=gs_effect_create(text,"motive_blur.effect",&failure);
    if(f->effect) {
        f->image=gs_effect_get_param_by_name(f->effect,"image");
        f->step=gs_effect_get_param_by_name(f->effect,"blur_step");
        f->pass=gs_texrender_create(GS_RGBA,GS_ZS_NONE);
    }
    obs_leave_graphics();
    free(text);bfree(failure);
    // A shell without its effect can never render: fail creation instead.
    if(!f->effect || !f->pass || !f->image || !f->step) {blur_destroy(f);return NULL;}
    blur_update(f,settings);
    return f;
}
static void blur_defaults(obs_data_t *settings) {obs_data_set_default_double(settings,"radius",8.0);}
static void blur_render(void *data,gs_effect_t *unused) {
    (void)unused;
    blur_filter *f=data;
    obs_source_t *target=obs_filter_get_target(f->context);
    uint32_t width=target ? obs_source_get_base_width(target):0,height=target ? obs_source_get_base_height(target):0;
    float radius=atomic_load(&f->radius_milli)/1000.f;
    if(radius<0.05f || !width || !height) {obs_source_skip_video_filter(f->context);return;}
    if(!obs_source_process_filter_begin(f->context,GS_RGBA,OBS_NO_DIRECT_RENDERING))return;
    float spread=radius/BLUR_PAIRS;struct vec2 step;
    // Pass 1, horizontal: the filter input into our own target, copied exactly.
    gs_texrender_reset(f->pass);
    gs_blend_state_push();gs_blend_function(GS_BLEND_ONE,GS_BLEND_ZERO);
    bool horizontal=gs_texrender_begin(f->pass,width,height);
    if(horizontal) {
        struct vec4 clear;vec4_zero(&clear);gs_clear(GS_CLEAR_COLOR,&clear,0.f,0);
        gs_ortho(0.f,(float)width,0.f,(float)height,-100.f,100.f);
        vec2_set(&step,spread/width,0.f);gs_effect_set_vec2(f->step,&step);
        obs_source_process_filter_end(f->context,f->effect,width,height);
        gs_texrender_end(f->pass);
    }
    gs_blend_state_pop();
    gs_texture_t *texture=horizontal ? gs_texrender_get_texture(f->pass):NULL;
    if(!texture)return;
    // Pass 2, vertical: into whatever the caller is rendering to.
    vec2_set(&step,0.f,spread/height);gs_effect_set_vec2(f->step,&step);
    gs_effect_set_texture(f->image,texture);
    while(gs_effect_loop(f->effect,"Draw"))gs_draw_sprite(texture,0,width,height);
}
static struct obs_source_info blur_filter_info={.id="motive_blur_filter",.type=OBS_SOURCE_TYPE_FILTER,
    .output_flags=OBS_SOURCE_VIDEO,.get_name=blur_name,.create=blur_create,.destroy=blur_destroy,
    .update=blur_update,.get_defaults=blur_defaults,.video_render=blur_render};

#include "virtual-background.inc"
static bool video_filters_attempted,video_filters_module_loaded;
/* The official module is optional at startup: Motive without it still runs,
 * and any chain that needs it is rejected with a precise code. */
static void video_filters_init(motive_engine *e) {
    if(video_filters_attempted)return;
    video_filters_attempted=true;
    // Another subsystem may already have opened obs-filters (audio filters live there too).
    if(video_filter_registered("crop_filter"))video_filters_module_loaded=true;
    else {
        char saved[sizeof(e->error)];memcpy(saved,e->error,sizeof(saved));
        video_filters_module_loaded=load_module(e,"obs-filters");
        memcpy(e->error,saved,sizeof(saved));
    }
    obs_register_source(&blur_filter_info);
    virtual_background_register();
}
typedef struct {
    size_t count;
    visual_filter next[MOTIVE_MAX_FILTERS];
    bool created[MOTIVE_MAX_FILTERS],changed[MOTIVE_MAX_FILTERS];
} filter_plan;
static void filter_plan_discard(filter_plan *plan) {
    for(size_t i=0;i<plan->count;i++) {
        if(plan->created[i] && plan->next[i].filter)obs_source_release(plan->next[i].filter);
        free(plan->next[i].settings);
    }
    plan->count=0;
}
static void video_filters_release(visual_source *s) {
    for(size_t i=0;i<s->filter_count;i++) {
        if(s->source)obs_source_filter_remove(s->source,s->filters[i].filter);
        obs_source_release(s->filters[i].filter);free(s->filters[i].settings);
    }
    s->filter_count=0;
}
static bool video_filters_stage(motive_engine *e,visual_source *s,NSArray *desired,filter_plan *plan) {
    memset(plan,0,sizeof(*plan));
    if(![desired isKindOfClass:NSArray.class])desired=@[];
    if(desired.count>MOTIVE_MAX_FILTERS) {snprintf(e->error,sizeof(e->error),"FILTER_LIMIT");return false;}
    if(desired.count)video_filters_init(e);
    for(NSDictionary *d in desired) {
        NSString *id=[d isKindOfClass:NSDictionary.class] ? d[@"id"]:nil,*type=id ? d[@"type"]:nil,*settings=id ? d[@"settings"]:nil;
        if(![id isKindOfClass:NSString.class] || ![type isKindOfClass:NSString.class] || ![settings isKindOfClass:NSString.class] ||
            ![d[@"enabled"] isKindOfClass:NSNumber.class] || !id.length || id.length>=sizeof(plan->next[0].id) ||
            !video_filter_type_allowed(type.UTF8String)) {
            snprintf(e->error,sizeof(e->error),"INVALID_FILTER_CHAIN");goto fail;
        }
        if(!video_filter_registered(type.UTF8String)) {
            snprintf(e->error,sizeof(e->error),"VIDEO_FILTER_UNAVAILABLE: %s is not registered",type.UTF8String);goto fail;
        }
        for(size_t i=0;i<plan->count;i++) if(!strcmp(plan->next[i].id,id.UTF8String)) {
            snprintf(e->error,sizeof(e->error),"INVALID_FILTER_CHAIN");goto fail;
        }
        size_t index=plan->count++;visual_filter *next=&plan->next[index];
        snprintf(next->id,sizeof(next->id),"%s",id.UTF8String);snprintf(next->type,sizeof(next->type),"%s",type.UTF8String);
        next->enabled=[d[@"enabled"] boolValue];next->settings=strdup(settings.UTF8String);
        for(size_t i=0;i<s->filter_count;i++) if(!strcmp(s->filters[i].id,next->id) && !strcmp(s->filters[i].type,next->type)) {
            next->filter=s->filters[i].filter;plan->changed[index]=strcmp(s->filters[i].settings,next->settings)!=0;
        }
        if(next->filter)continue;
        obs_data_t *data=obs_data_create_from_json(next->settings);
        if(!data) {snprintf(e->error,sizeof(e->error),"INVALID_FILTER_CHAIN");goto fail;}
        next->filter=obs_source_create_private(next->type,next->id,data);obs_data_release(data);
        plan->created[index]=true;
        if(!next->filter || obs_obj_invalid(next->filter)) {
            snprintf(e->error,sizeof(e->error),"VIDEO_FILTER_CREATE_FAILED: %s",next->type);goto fail;
        }
    }
    return true;
fail:
    filter_plan_discard(plan);return false;
}
/* Cannot fail: every object already exists. */
static void video_filters_commit(visual_source *s,filter_plan *plan) {
    for(size_t i=0;i<s->filter_count;i++) {
        bool kept=false;
        for(size_t j=0;j<plan->count;j++) if(plan->next[j].filter==s->filters[i].filter)kept=true;
        if(!kept) {obs_source_filter_remove(s->source,s->filters[i].filter);obs_source_release(s->filters[i].filter);}
        free(s->filters[i].settings);
    }
    for(size_t i=0;i<plan->count;i++) {
        visual_filter *next=&plan->next[i];
        if(plan->created[i]) {
            obs_source_set_enabled(next->filter,next->enabled);
            obs_source_filter_add(s->source,next->filter);
        } else {
            if(plan->changed[i]) {
                obs_data_t *data=obs_data_create_from_json(next->settings);
                if(data) {obs_source_update(next->filter,data);obs_data_release(data);}
            }
            if(obs_source_enabled(next->filter)!=next->enabled)obs_source_set_enabled(next->filter,next->enabled);
        }
    }
    for(size_t k=0;k<plan->count;k++)
        obs_source_filter_set_index(s->source,plan->next[plan->count-1-k].filter,k);
    memcpy(s->filters,plan->next,sizeof(s->filters));s->filter_count=plan->count;plan->count=0;
}
/* A live edit that changes which filters render, or in what order, is
 * committed between two frames. From the owner thread it can land in the
 * middle of a frame, and libobs then draws the layer wrong or not at all for
 * that frame of a recording: a filter removed while it is being drawn draws
 * nothing, and crop and scale report 0x0 until their first video tick.
 * Graphics tasks run after a frame is rendered and before the next tick, so
 * a chain committed there is ticked before it is drawn and never changes
 * under a draw. The owner waits for that point; if the video thread does not
 * get there in time, it commits from here as before, the queued task does
 * nothing, and the late commit is counted. Settings-only edits (the slider
 * path) need none of this: libobs applies them in the tick. */
#include <util/threading.h>
enum {FILTER_COMMIT_QUEUED,FILTER_COMMIT_TAKEN,FILTER_COMMIT_WITHDRAWN};
typedef struct {atomic_int state;os_event_t *done;visual_source *source;filter_plan *plan;} filter_commit;
static atomic_uint_fast64_t filter_commits_between_frames,filter_commits_late;
static void filter_commit_run(void *param) {
    filter_commit *commit=param;int expected=FILTER_COMMIT_QUEUED;
    if(atomic_compare_exchange_strong(&commit->state,&expected,FILTER_COMMIT_TAKEN)) {
        video_filters_commit(commit->source,commit->plan);os_event_signal(commit->done);
    } else {os_event_destroy(commit->done);free(commit);}
}
static bool filter_plan_changes_drawing(visual_source *s,filter_plan *plan) {
    if(plan->count!=s->filter_count)return true;
    for(size_t i=0;i<plan->count;i++) {
        if(plan->created[i] || plan->next[i].filter!=s->filters[i].filter)return true;
        if(obs_source_enabled(plan->next[i].filter)!=plan->next[i].enabled)return true;
    }
    return false;
}
static void video_filters_commit_between_frames(visual_source *s,filter_plan *plan) {
    filter_commit *commit=filter_plan_changes_drawing(s,plan) ? calloc(1,sizeof(*commit)):NULL;
    if(commit && os_event_init(&commit->done,OS_EVENT_TYPE_MANUAL)) {free(commit);commit=NULL;}
    if(!commit) {video_filters_commit(s,plan);return;}
    commit->source=s;commit->plan=plan;
    obs_queue_task(OBS_TASK_GRAPHICS,filter_commit_run,commit,false);
    int expected=FILTER_COMMIT_QUEUED;
    if(os_event_timedwait(commit->done,200)
        && atomic_compare_exchange_strong(&commit->state,&expected,FILTER_COMMIT_WITHDRAWN)) {
        atomic_fetch_add(&filter_commits_late,1);
        video_filters_commit(s,plan);return;   // the queued task frees itself when it runs
    }
    os_event_wait(commit->done);   // taken: it has finished or is about to, and then never looks at the plan again
    os_event_destroy(commit->done);free(commit);
    atomic_fetch_add(&filter_commits_between_frames,1);
}
bool motive_sync_source_filters(motive_engine *e,const char *source_id,const char *json) {
    e->error[0]=0;
    visual_source *source=NULL;
    for(size_t i=0;i<e->visual_count;i++) if(!strcmp(e->visuals[i]->id,source_id))source=e->visuals[i];
    if(!source || !source->source) {snprintf(e->error,sizeof(e->error),"SOURCE_UNAVAILABLE");return false;}
    NSArray *desired=[NSJSONSerialization JSONObjectWithData:[@(json) dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
    if(![desired isKindOfClass:NSArray.class]) {snprintf(e->error,sizeof(e->error),"INVALID_FILTER_CHAIN");return false;}
    filter_plan plan;
    if(!video_filters_stage(e,source,desired,&plan))return false;
    video_filters_commit_between_frames(source,&plan);
    return true;
}
/* Observation only: what libobs actually has attached, in chain order. */
char *motive_video_filter_state(motive_engine *e) {
    video_filters_init(e);
    NSMutableDictionary *registered=[NSMutableDictionary dictionary];
    for(size_t i=0;i<VIDEO_FILTER_TYPES;i++)registered[@(video_filter_types[i])]=@(video_filter_registered(video_filter_types[i]));
    NSMutableArray *sources=[NSMutableArray array];
    for(size_t i=0;i<e->visual_count;i++) {
        visual_source *s=e->visuals[i];NSMutableArray *filters=[NSMutableArray array];
        for(size_t j=0;j<s->filter_count;j++) {
            visual_filter *f=&s->filters[j];int index=s->source ? obs_source_filter_get_index(s->source,f->filter):-1;
            NSMutableDictionary *entry=[@{@"id":@(f->id),@"type":@(f->type),@"enabled":@(obs_source_enabled(f->filter)),
                @"attached":index>=0?@YES:@NO,@"native_index":@(index)} mutableCopy];
            if(!strcmp(f->type,"motive_segmentation_filter"))entry[@"segmentation"]=segmentation_state(f->filter);
            if(!strcmp(f->type,"motive_backdrop_filter"))entry[@"backdrop"]=backdrop_state(f->filter);
            [filters addObject:entry];
        }
        [sources addObject:@{@"id":@(s->id),@"filters":filters,
            @"native_filter_count":@(s->source ? obs_source_filter_count(s->source):0),
            @"frame_monitor":s->watch?@YES:@NO,
            @"width":@(s->source ? obs_source_get_width(s->source):0),@"height":@(s->source ? obs_source_get_height(s->source):0),
            @"base_width":@(s->source ? obs_source_get_base_width(s->source):0),@"base_height":@(s->source ? obs_source_get_base_height(s->source):0)}];
    }
    NSDictionary *state=@{@"available":@YES,@"module_loaded":@(video_filters_module_loaded),@"registered":registered,@"sources":sources,
        @"live_commits":@{@"between_frames":@(atomic_load(&filter_commits_between_frames)),@"late":@(atomic_load(&filter_commits_late))}};
    NSData *data=[NSJSONSerialization dataWithJSONObject:state options:0 error:nil];
    return strdup([[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding].UTF8String);
}
