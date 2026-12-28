/* Studio mode: an optional second view of one existing scene.
 *
 * Program keeps its only OBS mix, clock and encoders. This view renders the
 * selected scene from OBS's official main-rendered callback into a small
 * private texture, so it can never reach an output. It is created on demand
 * and costs nothing while studio mode is off.
 *
 * Owner thread: every entry point. Graphics thread: studio_preview_render and
 * the gs_* objects. `lock` only covers the scene pointer and the CPU pixels;
 * no OBS call is made by the owner while holding it. */
#include <graphics/graphics.h>
struct studio_preview {
    pthread_mutex_t lock;
    obs_source_t *scene;            /* strong reference, counted as showing */
    char scene_id[64];
    uint8_t *pixels;uint64_t sequence;
    uint32_t base_width,base_height,width,height;unsigned divisor;
    gs_texrender_t *render[2];gs_stagesurf_t *stage;unsigned current;bool drawn,staged,failed;uint64_t tick;
    atomic_uint_fast64_t renders,graphics_ns,busy_drops;
};
static void studio_preview_render(void *data) {
    struct studio_preview *p=data;
    if(p->failed || p->tick++%p->divisor)return;
    uint64_t begin=os_gettime_ns();
    for(unsigned i=0;i<2;i++)if(!p->render[i])p->render[i]=gs_texrender_create(GS_BGRA,GS_ZS_NONE);
    if(!p->stage)p->stage=gs_stagesurface_create(p->width,p->height,GS_BGRA);
    if(!p->render[0] || !p->render[1] || !p->stage){p->failed=true;return;}
    /* Three steps, one pass apart: draw, stage, read. Staging or reading what
     * was just drawn makes the driver wait for the GPU on the thread that also
     * renders Program (measured in docs/h23-studio-extras.md). */
    if(p->staged) {
        uint8_t *data=NULL;uint32_t stride=0;
        if(gs_stagesurface_map(p->stage,&data,&stride)) {
            if(!pthread_mutex_trylock(&p->lock)) {
                for(uint32_t y=0;y<p->height;y++)memcpy(p->pixels+(size_t)y*p->width*4,data+(size_t)y*stride,(size_t)p->width*4);
                p->sequence++;pthread_mutex_unlock(&p->lock);
            } else atomic_fetch_add(&p->busy_drops,1);
            gs_stagesurface_unmap(p->stage);
        }
        p->staged=false;
    }
    if(p->drawn) {
        gs_stage_texture(p->stage,gs_texrender_get_texture(p->render[p->current]));
        p->staged=true;p->drawn=false;
    }
    pthread_mutex_lock(&p->lock);
    obs_source_t *scene=obs_source_get_ref(p->scene);
    pthread_mutex_unlock(&p->lock);
    if(!scene)return;
    p->current^=1;gs_texrender_t *render=p->render[p->current];
    gs_texrender_reset(render);
    if(gs_texrender_begin_with_color_space(render,p->width,p->height,GS_CS_SRGB)) {
        struct vec4 clear;vec4_zero(&clear);
        gs_clear(GS_CLEAR_COLOR,&clear,0,0);
        gs_ortho(0,(float)p->base_width,0,(float)p->base_height,-100,100);
        obs_source_video_render(scene);
        gs_texrender_end(render);p->drawn=true;atomic_fetch_add(&p->renders,1);
    }
    obs_source_release(scene);
    atomic_fetch_add(&p->graphics_ns,os_gettime_ns()-begin);
}
static void studio_preview_stop(motive_engine *e) {
    struct studio_preview *p=e->studio_preview;
    if(!p)return;
    /* Shares OBS's callback mutex: returns only after a running render ended. */
    obs_remove_main_rendered_callback(studio_preview_render,p);
    e->studio_preview=NULL;
    if(p->scene){obs_source_dec_showing(p->scene);obs_source_release(p->scene);}
    obs_enter_graphics();
    for(unsigned i=0;i<2;i++)gs_texrender_destroy(p->render[i]);gs_stagesurface_destroy(p->stage);
    obs_leave_graphics();
    pthread_mutex_destroy(&p->lock);free(p->pixels);free(p);
}
/* NULL or "" turns the view off. Calling again with the same scene after a
 * graph edit moves the view to the rebuilt scene without a gap. */
bool motive_studio_preview_set(motive_engine *e,const char *id) {
    e->error[0]=0;
    if(!id || !*id){studio_preview_stop(e);return true;}
    if(!e->video_ready){snprintf(e->error,sizeof(e->error),"VIDEO_UNAVAILABLE");return false;}
    visual_scene *target=scene_find(e,id);
    if(!target){snprintf(e->error,sizeof(e->error),"SCENE_UNAVAILABLE");return false;}
    obs_source_t *scene=obs_scene_get_source(target->scene);
    struct studio_preview *p=e->studio_preview;
    if(!p) {
        p=calloc(1,sizeof(*p));
        if(!p){snprintf(e->error,sizeof(e->error),"PREVIEW_ALLOCATION_FAILED");return false;}
        /* 540p-class view at most at 30 FPS, whatever the production canvas. */
        bool wide=e->width>e->height;
        p->base_width=e->width;p->base_height=e->height;
        p->width=wide ? 960:540;p->height=wide ? 540:960;p->divisor=e->fps>30 ? 2:1;
        p->pixels=calloc((size_t)p->width*p->height,4);
        if(!p->pixels){free(p);snprintf(e->error,sizeof(e->error),"PREVIEW_ALLOCATION_FAILED");return false;}
        pthread_mutex_init(&p->lock,NULL);
    } else if(p->scene==scene) return true;
    obs_source_get_ref(scene);obs_source_inc_showing(scene);
    pthread_mutex_lock(&p->lock);
    obs_source_t *old=p->scene;p->scene=scene;
    pthread_mutex_unlock(&p->lock);
    snprintf(p->scene_id,sizeof(p->scene_id),"%s",id);
    if(old){obs_source_dec_showing(old);obs_source_release(old);}
    if(!e->studio_preview){e->studio_preview=p;obs_add_main_rendered_callback(studio_preview_render,p);}
    return true;
}
uint64_t motive_studio_preview_frame(motive_engine *e,uint8_t *dest,size_t len,uint32_t *width,uint32_t *height) {
    struct studio_preview *p=e->studio_preview;
    if(!p)return 0;
    *width=p->width;*height=p->height;
    pthread_mutex_lock(&p->lock);
    uint64_t sequence=p->sequence;
    if(dest && len>=(size_t)p->width*p->height*4)memcpy(dest,p->pixels,(size_t)p->width*p->height*4);
    pthread_mutex_unlock(&p->lock);
    return sequence;
}
char *motive_studio_preview_info(motive_engine *e) {
    struct studio_preview *p=e->studio_preview;NSDictionary *info=@{@"active":@NO};
    if(p) {
        uint64_t renders=atomic_load(&p->renders);
        info=@{@"active":@YES,@"scene_id":@(p->scene_id),@"width":@(p->width),@"height":@(p->height),
            @"max_fps":@(e->fps/p->divisor),@"renders":@(renders),@"busy_drops":@(atomic_load(&p->busy_drops)),
            @"graphics_us_mean":renders ? @(atomic_load(&p->graphics_ns)/renders/1000):[NSNull null]};
    }
    NSData *json=[NSJSONSerialization dataWithJSONObject:info options:0 error:nil];
    return strdup([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
}
