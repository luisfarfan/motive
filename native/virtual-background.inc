/* H23 virtual background: two effect filters of Motive's own.
 *
 * motive_segmentation_filter  Apple Vision produces a person matte; the
 *     full-resolution frame never leaves the GPU. Only a small downscaled copy
 *     (at most 1024 px wide) is read back for Vision, on a serial queue, so the
 *     libobs render thread never waits for inference. Until the first matte
 *     arrives the subject is hidden (fail closed: the real room is not shown).
 * motive_backdrop_filter  draws a colour, an image or a looping video behind
 *     whatever the chain produced so far, cover-fitted to the source size.
 *
 * Both are created only through the closed list in video-filters.inc with
 * settings built in Rust. */
#import <Vision/Vision.h>
#import <CoreVideo/CoreVideo.h>
#include <os/lock.h>

/* Draw a texture the way libobs draws a filter result (render_filter_tex). */
static void vb_draw(gs_texture_t *texture,gs_effect_t *effect,gs_eparam_t *image,const char *technique,uint32_t width,uint32_t height) {
    const bool linear=gs_get_linear_srgb(),previous=gs_framebuffer_srgb_enabled();
    gs_enable_framebuffer_srgb(linear);
    if(linear)gs_effect_set_texture_srgb(image,texture);else gs_effect_set_texture(image,texture);
    while(gs_effect_loop(effect,technique))gs_draw_sprite(texture,0,width,height);
    gs_enable_framebuffer_srgb(previous);
}
/* The filter input at source size, as obs_source_process_filter_begin renders
 * it, into a target we keep: the segmentation filter reads it three times. */
static bool vb_capture_target(obs_source_t *context,gs_texrender_t *into,uint32_t width,uint32_t height) {
    obs_source_t *target=obs_filter_get_target(context),*parent=obs_filter_get_parent(context);
    if(!target || !parent)return false;
    gs_texrender_reset(into);
    if(!gs_texrender_begin(into,width,height))return false;
    gs_blend_state_push();
    gs_blend_function_separate(GS_BLEND_SRCALPHA,GS_BLEND_INVSRCALPHA,GS_BLEND_ONE,GS_BLEND_INVSRCALPHA);
    struct vec4 clear;vec4_zero(&clear);gs_clear(GS_CLEAR_COLOR,&clear,0.f,0);
    gs_ortho(0.f,(float)width,0.f,(float)height,-100.f,100.f);
    uint32_t flags=obs_source_get_output_flags(parent);
    if(target==parent && !(flags&OBS_SOURCE_CUSTOM_DRAW) && !(flags&OBS_SOURCE_ASYNC))obs_source_default_render(target);
    else obs_source_video_render(target);
    gs_blend_state_pop();
    gs_texrender_end(into);
    return true;
}

/* ---------- Vision worker ---------- */
enum {SEG_FAST=0,SEG_BALANCED=1,SEG_ACCURATE=2};
typedef struct {
    atomic_uint_fast64_t submitted,skipped_busy,skipped_paced,masks,failures;
    atomic_uint_fast64_t inference_ns_total,inference_ns_last,inference_ns_max;
    atomic_uint mask_width,mask_height,input_width,input_height;
} segmenter_stats;
@interface MotiveSegmenter : NSObject
- (instancetype)initWithStats:(segmenter_stats *)stats;
/* Render thread. Copies the small BGRA frame and returns at once. */
- (void)submit:(const uint8_t *)pixels linesize:(uint32_t)linesize width:(uint32_t)width height:(uint32_t)height quality:(int)quality stamp:(uint64_t)stamp;
/* Render thread. The newest matte not yet taken; the caller frees `*bytes`. */
- (BOOL)take:(uint8_t **)bytes width:(uint32_t *)width height:(uint32_t *)height stamp:(uint64_t *)stamp;
- (BOOL)busy;
- (void)invalidate;
@end
@implementation MotiveSegmenter {
    dispatch_queue_t _queue;
    segmenter_stats *_stats;
    atomic_bool _busy,_dead;
    atomic_uint_fast64_t _restAfter,_finished;
    os_unfair_lock _lock;
    uint8_t *_mask;uint32_t _maskWidth,_maskHeight;uint64_t _maskStamp;BOOL _fresh;
    VNGeneratePersonSegmentationRequest *_request;VNSequenceRequestHandler *_handler;int _quality;
    CVPixelBufferRef _input;
}
- (instancetype)initWithStats:(segmenter_stats *)stats {
    if((self=[super init])) {
        _queue=dispatch_queue_create("local.motive.person-segmentation",dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL,QOS_CLASS_USER_INITIATED,0));
        _stats=stats;_lock=OS_UNFAIR_LOCK_INIT;_quality=-1;atomic_init(&_busy,false);atomic_init(&_dead,false);
    }
    return self;
}
- (void)dealloc {
    free(_mask);
    if(_input)CVPixelBufferRelease(_input);
}
/* A matte that takes longer than a frame keeps the GPU for itself while it
 * runs. Starting the next one at once starves the programme render (measured:
 * `accurate` at 1080p made libobs lag frames), so such a level rests for as
 * long as it worked: at most half of the GPU time is the matte's. */
#define SEG_PACED_FROM_NS 40000000ULL
#define SEG_REST_LIMIT_NS 250000000ULL
- (BOOL)busy {
    if(atomic_load(&_busy))return YES;
    uint64_t rest=atomic_load(&_restAfter);
    if(rest && os_gettime_ns()-atomic_load(&_finished)<rest) {atomic_fetch_add(&_stats->skipped_paced,1);return YES;}
    return NO;
}
/* The filter owns the statistics block; after this no block touches it. */
- (void)invalidate {
    atomic_store(&_dead,true);
    dispatch_sync(_queue,^{});
}
- (void)submit:(const uint8_t *)pixels linesize:(uint32_t)linesize width:(uint32_t)width height:(uint32_t)height quality:(int)quality stamp:(uint64_t)stamp {
    if(atomic_exchange(&_busy,true)) {atomic_fetch_add(&_stats->skipped_busy,1);return;}
    // The queue is idle here, so the reusable input buffer is ours to fill.
    if(!_input || CVPixelBufferGetWidth(_input)!=width || CVPixelBufferGetHeight(_input)!=height) {
        if(_input)CVPixelBufferRelease(_input);
        _input=NULL;
        NSDictionary *attributes=@{(id)kCVPixelBufferIOSurfacePropertiesKey:@{}};
        CVPixelBufferCreate(NULL,width,height,kCVPixelFormatType_32BGRA,(__bridge CFDictionaryRef)attributes,&_input);
    }
    if(!_input || CVPixelBufferLockBaseAddress(_input,0)!=kCVReturnSuccess) {
        atomic_fetch_add(&_stats->failures,1);atomic_store(&_busy,false);return;
    }
    uint8_t *base=CVPixelBufferGetBaseAddress(_input);size_t stride=CVPixelBufferGetBytesPerRow(_input);
    for(uint32_t y=0;y<height;y++)memcpy(base+y*stride,pixels+(size_t)y*linesize,(size_t)width*4);
    CVPixelBufferUnlockBaseAddress(_input,0);
    atomic_fetch_add(&_stats->submitted,1);
    atomic_store(&_stats->input_width,width);atomic_store(&_stats->input_height,height);
    CVPixelBufferRef input=CVPixelBufferRetain(_input);
    dispatch_async(_queue,^{
        @autoreleasepool {
            if(!atomic_load(&self->_dead))[self run:input quality:quality stamp:stamp];
        }
        CVPixelBufferRelease(input);
        atomic_store(&self->_finished,os_gettime_ns());
        atomic_store(&self->_busy,false);
    });
}
- (void)run:(CVPixelBufferRef)input quality:(int)quality stamp:(uint64_t)stamp {
    if(!_request || _quality!=quality) {
        // A stateful request keeps Vision's own temporal smoothing between frames.
        _request=[VNGeneratePersonSegmentationRequest new];
        _request.qualityLevel=quality==SEG_FAST ? VNGeneratePersonSegmentationRequestQualityLevelFast:
            quality==SEG_ACCURATE ? VNGeneratePersonSegmentationRequestQualityLevelAccurate:
            VNGeneratePersonSegmentationRequestQualityLevelBalanced;
        _request.outputPixelFormat=kCVPixelFormatType_OneComponent8;
        _handler=[VNSequenceRequestHandler new];_quality=quality;
    }
    uint64_t started=os_gettime_ns();NSError *error=nil;
    BOOL ok=[_handler performRequests:@[_request] onCVPixelBuffer:input error:&error];
    uint64_t elapsed=os_gettime_ns()-started;
    VNPixelBufferObservation *observation=ok ? _request.results.firstObject:nil;
    CVPixelBufferRef matte=observation.pixelBuffer;
    if(!matte || CVPixelBufferLockBaseAddress(matte,kCVPixelBufferLock_ReadOnly)!=kCVReturnSuccess) {
        atomic_fetch_add(&_stats->failures,1);return;
    }
    uint32_t width=(uint32_t)CVPixelBufferGetWidth(matte),height=(uint32_t)CVPixelBufferGetHeight(matte);
    size_t stride=CVPixelBufferGetBytesPerRow(matte);const uint8_t *base=CVPixelBufferGetBaseAddress(matte);
    uint8_t *copy=width && height && width<=4096 && height<=4096 ? malloc((size_t)width*height):NULL;
    if(copy)for(uint32_t y=0;y<height;y++)memcpy(copy+(size_t)y*width,base+y*stride,width);
    CVPixelBufferUnlockBaseAddress(matte,kCVPixelBufferLock_ReadOnly);
    if(!copy) {atomic_fetch_add(&_stats->failures,1);return;}
    os_unfair_lock_lock(&_lock);
    uint8_t *old=_mask;_mask=copy;_maskWidth=width;_maskHeight=height;_maskStamp=stamp;_fresh=YES;
    os_unfair_lock_unlock(&_lock);
    free(old);
    atomic_fetch_add(&_stats->masks,1);atomic_fetch_add(&_stats->inference_ns_total,elapsed);
    atomic_store(&_stats->inference_ns_last,elapsed);
    atomic_store(&_restAfter,elapsed<SEG_PACED_FROM_NS ? 0:elapsed<SEG_REST_LIMIT_NS ? elapsed:SEG_REST_LIMIT_NS);
    if(elapsed>atomic_load(&_stats->inference_ns_max))atomic_store(&_stats->inference_ns_max,elapsed);
    atomic_store(&_stats->mask_width,width);atomic_store(&_stats->mask_height,height);
}
- (BOOL)take:(uint8_t **)bytes width:(uint32_t *)width height:(uint32_t *)height stamp:(uint64_t *)stamp {
    os_unfair_lock_lock(&_lock);
    BOOL fresh=_fresh;
    if(fresh) {*bytes=_mask;*width=_maskWidth;*height=_maskHeight;*stamp=_maskStamp;_mask=NULL;_fresh=NO;}
    os_unfair_lock_unlock(&_lock);
    return fresh;
}
@end

/* ---------- person segmentation filter ---------- */
#define SEG_BLUR_PAIRS 12
typedef struct {
    obs_source_t *context;gs_effect_t *effect;
    gs_eparam_t *image,*mask_param,*blurred_param,*step,*edge_low,*edge_high;
    gs_texrender_t *frame,*small,*blur_a,*blur_b;
    gs_stagesurf_t *stage;uint32_t stage_width,stage_height;
    gs_texture_t *mask;uint32_t mask_width,mask_height;
    void *segmenter; /* MotiveSegmenter, retained */
    atomic_uint quality,softness_milli,blur_milli;atomic_int shift_milli;
    segmenter_stats worker;
    atomic_uint_fast64_t frames,render_ns_total,readback_ns_total,readbacks,mask_lag_ns_total,mask_lag_ns_last,mask_uploads;
    atomic_uint width,height;
} segmentation_filter;
static const char *segmentation_name(void *unused) {(void)unused;return "Motive person segmentation";}
static char *segmentation_effect_text(void) {
    float weights[SEG_BLUR_PAIRS+1],total=0;
    for(int i=0;i<=SEG_BLUR_PAIRS;i++) {
        float t=(float)i/SEG_BLUR_PAIRS;weights[i]=expf(-(t*t)/(2*0.4f*0.4f));total+=i?2*weights[i]:weights[i];
    }
    size_t size=8192+SEG_BLUR_PAIRS*256;char *text=malloc(size);size_t used=0;
    used+=snprintf(text+used,size-used,
        "uniform float4x4 ViewProj;\nuniform texture2d image;\nuniform texture2d mask;\nuniform texture2d blurred;\n"
        "uniform float2 blur_step;\nuniform float edge_low;\nuniform float edge_high;\n"
        "sampler_state linearSampler {\n\tFilter = Linear;\n\tAddressU = Clamp;\n\tAddressV = Clamp;\n};\n"
        "struct VertData {\n\tfloat4 pos : POSITION;\n\tfloat2 uv : TEXCOORD0;\n};\n"
        "VertData VSDefault(VertData v_in)\n{\n\tVertData vert_out;\n"
        "\tvert_out.pos = mul(float4(v_in.pos.xyz, 1.0), ViewProj);\n\tvert_out.uv = v_in.uv;\n\treturn vert_out;\n}\n"
        "float Matte(float2 uv)\n{\n\tfloat m = mask.Sample(linearSampler, uv).r;\n"
        "\tfloat t = saturate((m - edge_low) / (edge_high - edge_low));\n\treturn t * t * (3.0 - 2.0 * t);\n}\n"
        "float4 PSCopy(VertData v_in) : TARGET\n{\n\treturn image.Sample(linearSampler, v_in.uv);\n}\n"
        "float4 PSHide(VertData v_in) : TARGET\n{\n\treturn float4(0.0, 0.0, 0.0, 0.0);\n}\n"
        "float4 PSMatte(VertData v_in) : TARGET\n{\n\treturn image.Sample(linearSampler, v_in.uv) * Matte(v_in.uv);\n}\n"
        "float4 PSBlurMatte(VertData v_in) : TARGET\n{\n\tfloat4 sharp = image.Sample(linearSampler, v_in.uv);\n"
        "\tfloat4 soft = blurred.Sample(linearSampler, v_in.uv);\n\treturn soft + (sharp - soft) * Matte(v_in.uv);\n}\n"
        "float4 PSBlurOnly(VertData v_in) : TARGET\n{\n\treturn blurred.Sample(linearSampler, v_in.uv);\n}\n"
        "float4 PSBlur(VertData v_in) : TARGET\n{\n"
        "\tfloat4 color = image.Sample(linearSampler, v_in.uv) * %.8f;\n",weights[0]/total);
    for(int i=1;i<=SEG_BLUR_PAIRS;i++)
        used+=snprintf(text+used,size-used,
            "\tcolor += (image.Sample(linearSampler, v_in.uv + blur_step * %d.0) + image.Sample(linearSampler, v_in.uv - blur_step * %d.0)) * %.8f;\n",
            i,i,weights[i]/total);
    used+=snprintf(text+used,size-used,"\treturn color;\n}\n");
    const char *techniques[][2]={{"Draw","PSCopy"},{"Hide","PSHide"},{"Matte","PSMatte"},{"BlurMatte","PSBlurMatte"},{"BlurOnly","PSBlurOnly"},{"Blur","PSBlur"}};
    for(size_t i=0;i<sizeof(techniques)/sizeof(techniques[0]);i++)
        used+=snprintf(text+used,size-used,
            "technique %s\n{\n\tpass\n\t{\n\t\tvertex_shader = VSDefault(v_in);\n\t\tpixel_shader = %s(v_in);\n\t}\n}\n",
            techniques[i][0],techniques[i][1]);
    return text;
}
static void segmentation_update(void *data,obs_data_t *settings) {
    segmentation_filter *f=data;
    long long quality=obs_data_get_int(settings,"quality");
    atomic_store(&f->quality,quality<0 ? 0:quality>2 ? 2:(unsigned)quality);
    double softness=obs_data_get_double(settings,"edge_softness"),shift=obs_data_get_double(settings,"edge_shift"),blur=obs_data_get_double(settings,"background_blur");
    if(!(softness>=0))softness=0;
    if(softness>1)softness=1;
    if(!(shift>=-1))shift=-1;
    if(shift>1)shift=1;
    if(!(blur>=0))blur=0;
    if(blur>64)blur=64;
    atomic_store(&f->softness_milli,(unsigned)(softness*1000));atomic_store(&f->shift_milli,(int)(shift*1000));
    atomic_store(&f->blur_milli,(unsigned)(blur*1000));
}
static void segmentation_destroy(void *data) {
    segmentation_filter *f=data;
    if(f->segmenter) {MotiveSegmenter *segmenter=CFBridgingRelease(f->segmenter);[segmenter invalidate];}
    obs_enter_graphics();
    gs_effect_destroy(f->effect);gs_texrender_destroy(f->frame);gs_texrender_destroy(f->small);
    gs_texrender_destroy(f->blur_a);gs_texrender_destroy(f->blur_b);
    gs_stagesurface_destroy(f->stage);gs_texture_destroy(f->mask);
    obs_leave_graphics();
    free(f);
}
static void *segmentation_create(obs_data_t *settings,obs_source_t *context) {
    segmentation_filter *f=calloc(1,sizeof(*f));f->context=context;
    char *text=segmentation_effect_text(),*failure=NULL;
    obs_enter_graphics();
    f->effect=gs_effect_create(text,"motive_person_segmentation.effect",&failure);
    if(f->effect) {
        f->image=gs_effect_get_param_by_name(f->effect,"image");f->mask_param=gs_effect_get_param_by_name(f->effect,"mask");
        f->blurred_param=gs_effect_get_param_by_name(f->effect,"blurred");f->step=gs_effect_get_param_by_name(f->effect,"blur_step");
        f->edge_low=gs_effect_get_param_by_name(f->effect,"edge_low");f->edge_high=gs_effect_get_param_by_name(f->effect,"edge_high");
        f->frame=gs_texrender_create(GS_RGBA,GS_ZS_NONE);f->small=gs_texrender_create(GS_BGRA,GS_ZS_NONE);
        f->blur_a=gs_texrender_create(GS_RGBA,GS_ZS_NONE);f->blur_b=gs_texrender_create(GS_RGBA,GS_ZS_NONE);
    }
    obs_leave_graphics();
    if(failure)blog(LOG_ERROR,"motive person segmentation effect: %s",failure);
    free(text);bfree(failure);
    if(!f->effect || !f->image || !f->mask_param || !f->blurred_param || !f->step || !f->edge_low || !f->edge_high ||
        !f->frame || !f->small || !f->blur_a || !f->blur_b) {segmentation_destroy(f);return NULL;}
    f->segmenter=(void *)CFBridgingRetain([[MotiveSegmenter alloc] initWithStats:&f->worker]);
    segmentation_update(f,settings);
    return f;
}
static void segmentation_defaults(obs_data_t *settings) {
    obs_data_set_default_int(settings,"quality",SEG_BALANCED);obs_data_set_default_double(settings,"edge_softness",0.5);
    obs_data_set_default_double(settings,"edge_shift",0.0);obs_data_set_default_double(settings,"background_blur",0.0);
}
/* One texture into a target of another size, replacing its contents. */
static gs_texture_t *segmentation_pass(segmentation_filter *f,gs_texrender_t *into,gs_texture_t *from,const char *technique,uint32_t width,uint32_t height) {
    gs_texrender_reset(into);
    if(!gs_texrender_begin(into,width,height))return NULL;
    gs_blend_state_push();gs_blend_function(GS_BLEND_ONE,GS_BLEND_ZERO);
    struct vec4 clear;vec4_zero(&clear);gs_clear(GS_CLEAR_COLOR,&clear,0.f,0);
    gs_ortho(0.f,(float)width,0.f,(float)height,-100.f,100.f);
    const bool previous=gs_framebuffer_srgb_enabled();
    gs_enable_framebuffer_srgb(false);
    gs_effect_set_texture(f->image,from);
    while(gs_effect_loop(f->effect,technique))gs_draw_sprite(from,0,width,height);
    gs_enable_framebuffer_srgb(previous);
    gs_blend_state_pop();
    gs_texrender_end(into);
    return gs_texrender_get_texture(into);
}
static void segmentation_render(void *data,gs_effect_t *unused) {
    (void)unused;
    segmentation_filter *f=data;uint64_t started=os_gettime_ns();
    obs_source_t *target=obs_filter_get_target(f->context);
    uint32_t width=target ? obs_source_get_base_width(target):0,height=target ? obs_source_get_base_height(target):0;
    if(!width || !height || width>8192 || height>8192) {obs_source_skip_video_filter(f->context);return;}
    if(!vb_capture_target(f->context,f->frame,width,height)) {obs_source_skip_video_filter(f->context);return;}
    gs_texture_t *frame=gs_texrender_get_texture(f->frame);
    if(!frame)return;
    atomic_store(&f->width,width);atomic_store(&f->height,height);
    MotiveSegmenter *segmenter=(__bridge MotiveSegmenter *)f->segmenter;
    int quality=(int)atomic_load(&f->quality);
    // A new matte, if the worker finished one since the last frame.
    uint8_t *bytes=NULL;uint32_t mask_width=0,mask_height=0;uint64_t stamp=0;
    if([segmenter take:&bytes width:&mask_width height:&mask_height stamp:&stamp]) {
        if(f->mask && (f->mask_width!=mask_width || f->mask_height!=mask_height)) {gs_texture_destroy(f->mask);f->mask=NULL;}
        if(!f->mask) {f->mask=gs_texture_create(mask_width,mask_height,GS_R8,1,NULL,GS_DYNAMIC);f->mask_width=mask_width;f->mask_height=mask_height;}
        if(f->mask) {
            gs_texture_set_image(f->mask,bytes,mask_width,false);
            uint64_t lag=os_gettime_ns()-stamp;
            atomic_store(&f->mask_lag_ns_last,lag);atomic_fetch_add(&f->mask_lag_ns_total,lag);atomic_fetch_add(&f->mask_uploads,1);
        }
        free(bytes);
    }
    // Hand Vision a small copy of this frame when it is idle.
    if(![segmenter busy]) {
        uint32_t small_width=quality==SEG_FAST ? 384:quality==SEG_ACCURATE ? 1024:512;
        if(small_width>width)small_width=width;
        uint32_t small_height=(uint32_t)((uint64_t)small_width*height/width);
        if(small_height<16)small_height=16;
        gs_texture_t *small=segmentation_pass(f,f->small,frame,"Draw",small_width,small_height);
        if(small) {
            if(f->stage && (f->stage_width!=small_width || f->stage_height!=small_height)) {gs_stagesurface_destroy(f->stage);f->stage=NULL;}
            if(!f->stage) {f->stage=gs_stagesurface_create(small_width,small_height,GS_BGRA);f->stage_width=small_width;f->stage_height=small_height;}
            uint8_t *pixels=NULL;uint32_t linesize=0;uint64_t readback=os_gettime_ns();
            if(f->stage) {
                gs_stage_texture(f->stage,small);
                if(gs_stagesurface_map(f->stage,&pixels,&linesize)) {
                    [segmenter submit:pixels linesize:linesize width:small_width height:small_height quality:quality stamp:readback];
                    gs_stagesurface_unmap(f->stage);
                }
            }
            atomic_fetch_add(&f->readback_ns_total,os_gettime_ns()-readback);atomic_fetch_add(&f->readbacks,1);
        }
    }
    float blur=atomic_load(&f->blur_milli)/1000.f;
    gs_texture_t *blurred=NULL;
    if(blur>=0.05f) {
        // Half resolution: bilinear downsampling is part of the blur and halves both passes.
        uint32_t half_width=width>1 ? width/2:1,half_height=height>1 ? height/2:1;
        float spread=blur/2.f/SEG_BLUR_PAIRS;struct vec2 step;
        vec2_set(&step,spread/half_width,0.f);gs_effect_set_vec2(f->step,&step);
        gs_texture_t *horizontal=segmentation_pass(f,f->blur_a,frame,"Blur",half_width,half_height);
        if(horizontal) {
            vec2_set(&step,0.f,spread/half_height);gs_effect_set_vec2(f->step,&step);
            blurred=segmentation_pass(f,f->blur_b,horizontal,"Blur",half_width,half_height);
        }
    }
    // Softness widens the ramp around the threshold; shift moves the threshold.
    float softness=atomic_load(&f->softness_milli)/1000.f,shift=atomic_load(&f->shift_milli)/1000.f;
    float centre=0.5f-0.35f*shift,half=0.02f+0.38f*softness;
    float low=centre-half,high=centre+half;
    if(low<0.f)low=0.f;
    if(high>1.f)high=1.f;
    if(high-low<0.01f)high=low+0.01f;
    gs_effect_set_float(f->edge_low,low);gs_effect_set_float(f->edge_high,high);
    const char *technique="Hide";
    if(f->mask) {
        gs_effect_set_texture(f->mask_param,f->mask);
        technique=blurred ? "BlurMatte":"Matte";
    } else if(blurred)technique="BlurOnly";
    if(blurred)gs_effect_set_texture(f->blurred_param,blurred);
    vb_draw(frame,f->effect,f->image,technique,width,height);
    atomic_fetch_add(&f->frames,1);atomic_fetch_add(&f->render_ns_total,os_gettime_ns()-started);
}
static struct obs_source_info segmentation_filter_info={.id="motive_segmentation_filter",.type=OBS_SOURCE_TYPE_FILTER,
    .output_flags=OBS_SOURCE_VIDEO,.get_name=segmentation_name,.create=segmentation_create,.destroy=segmentation_destroy,
    .update=segmentation_update,.get_defaults=segmentation_defaults,.video_render=segmentation_render};
/* Cumulative counters; a reader takes two samples and subtracts. */
static NSDictionary *segmentation_state(obs_source_t *filter) {
    segmentation_filter *f=obs_obj_get_data(filter);
    if(!f)return @{};
    static const char *const names[]={"fast","balanced","accurate"};
    return @{@"quality":@(names[atomic_load(&f->quality)%3]),
        @"source_width":@(atomic_load(&f->width)),@"source_height":@(atomic_load(&f->height)),
        @"vision_input_width":@(atomic_load(&f->worker.input_width)),@"vision_input_height":@(atomic_load(&f->worker.input_height)),
        @"mask_width":@(atomic_load(&f->worker.mask_width)),@"mask_height":@(atomic_load(&f->worker.mask_height)),
        @"frames":@(atomic_load(&f->frames)),@"render_ns_total":@(atomic_load(&f->render_ns_total)),
        @"readbacks":@(atomic_load(&f->readbacks)),@"readback_ns_total":@(atomic_load(&f->readback_ns_total)),
        @"submitted":@(atomic_load(&f->worker.submitted)),@"skipped_busy":@(atomic_load(&f->worker.skipped_busy)),@"skipped_paced":@(atomic_load(&f->worker.skipped_paced)),
        @"masks":@(atomic_load(&f->worker.masks)),@"failures":@(atomic_load(&f->worker.failures)),
        @"inference_ns_total":@(atomic_load(&f->worker.inference_ns_total)),@"inference_ns_last":@(atomic_load(&f->worker.inference_ns_last)),
        @"inference_ns_max":@(atomic_load(&f->worker.inference_ns_max)),
        @"mask_uploads":@(atomic_load(&f->mask_uploads)),@"mask_lag_ns_total":@(atomic_load(&f->mask_lag_ns_total)),
        @"mask_lag_ns_last":@(atomic_load(&f->mask_lag_ns_last)),
        @"matte_ready":f->mask ? @YES:@NO};
}

/* ---------- backdrop filter ---------- */
enum {BACKDROP_COLOR=0,BACKDROP_IMAGE=1,BACKDROP_VIDEO=2};
typedef struct {
    obs_source_t *context;gs_texrender_t *target;
    pthread_mutex_t lock;obs_source_t *child;int mode;char path[2048];
    atomic_uint color;atomic_uint_fast64_t frames,children_created;
} backdrop_filter;
static const char *backdrop_name(void *unused) {(void)unused;return "Motive backdrop";}
static void backdrop_release_child(obs_source_t *child) {
    if(!child)return;
    obs_source_dec_active(child);obs_source_release(child);
}
static obs_source_t *backdrop_make_child(int mode,const char *path) {
    obs_data_t *s=obs_data_create();const char *type="image_source";
    if(mode==BACKDROP_IMAGE) {
        obs_data_set_string(s,"file",path);obs_data_set_bool(s,"unload",false);obs_data_set_bool(s,"linear_alpha",false);
    } else {
        type="ffmpeg_source";
        obs_data_set_string(s,"local_file",path);obs_data_set_bool(s,"is_local_file",true);obs_data_set_bool(s,"looping",true);
        obs_data_set_bool(s,"close_when_inactive",false);obs_data_set_bool(s,"restart_on_activate",false);
        obs_data_set_bool(s,"clear_on_media_end",false);obs_data_set_bool(s,"hw_decode",false);
        obs_data_set_bool(s,"seekable",true);obs_data_set_int(s,"speed_percent",100);obs_data_set_bool(s,"log_changes",false);
    }
    obs_source_t *child=obs_source_create_private(type,NULL,s);obs_data_release(s);
    if(child && obs_obj_invalid(child)) {obs_source_release(child);child=NULL;}
    if(child) {
        /* Visual only: a background video never joins the audio mix. */
        obs_source_set_audio_mixers(child,0);obs_source_set_muted(child,true);
        obs_source_set_monitoring_type(child,OBS_MONITORING_TYPE_NONE);
        obs_source_inc_active(child);
    }
    return child;
}
static void backdrop_update(void *data,obs_data_t *settings) {
    backdrop_filter *f=data;
    const char *mode_name=obs_data_get_string(settings,"mode"),*path=obs_data_get_string(settings,"path");
    int mode=!strcmp(mode_name,"image") ? BACKDROP_IMAGE:!strcmp(mode_name,"video") ? BACKDROP_VIDEO:BACKDROP_COLOR;
    atomic_store(&f->color,(unsigned)obs_data_get_int(settings,"color")&0xffffff);
    pthread_mutex_lock(&f->lock);
    bool same=f->mode==mode && (mode==BACKDROP_COLOR || !strcmp(f->path,path));
    pthread_mutex_unlock(&f->lock);
    if(same)return;
    obs_source_t *child=mode==BACKDROP_COLOR || strlen(path)>=sizeof(f->path) ? NULL:backdrop_make_child(mode,path);
    if(child)atomic_fetch_add(&f->children_created,1);
    pthread_mutex_lock(&f->lock);
    obs_source_t *old=f->child;f->child=child;f->mode=mode;
    snprintf(f->path,sizeof(f->path),"%s",mode==BACKDROP_COLOR ? "":path);
    pthread_mutex_unlock(&f->lock);
    backdrop_release_child(old);
}
static void backdrop_destroy(void *data) {
    backdrop_filter *f=data;
    backdrop_release_child(f->child);
    obs_enter_graphics();gs_texrender_destroy(f->target);obs_leave_graphics();
    pthread_mutex_destroy(&f->lock);free(f);
}
static void *backdrop_create(obs_data_t *settings,obs_source_t *context) {
    backdrop_filter *f=calloc(1,sizeof(*f));f->context=context;pthread_mutex_init(&f->lock,NULL);f->mode=-1;
    obs_enter_graphics();f->target=gs_texrender_create(GS_RGBA,GS_ZS_NONE);obs_leave_graphics();
    if(!f->target) {backdrop_destroy(f);return NULL;}
    backdrop_update(f,settings);
    return f;
}
static void backdrop_defaults(obs_data_t *settings) {
    obs_data_set_default_string(settings,"mode","color");obs_data_set_default_int(settings,"color",0x1b2838);
}
static void backdrop_render(void *data,gs_effect_t *unused) {
    (void)unused;
    backdrop_filter *f=data;
    obs_source_t *target=obs_filter_get_target(f->context);
    uint32_t width=target ? obs_source_get_base_width(target):0,height=target ? obs_source_get_base_height(target):0;
    if(!width || !height) {obs_source_skip_video_filter(f->context);return;}
    if(!obs_source_process_filter_begin(f->context,GS_RGBA,OBS_NO_DIRECT_RENDERING))return;
    pthread_mutex_lock(&f->lock);
    obs_source_t *child=f->child ? obs_source_get_ref(f->child):NULL;
    pthread_mutex_unlock(&f->lock);
    gs_effect_t *plain=obs_get_base_effect(OBS_EFFECT_DEFAULT);
    gs_texrender_reset(f->target);
    gs_blend_state_push();
    bool drawn=gs_texrender_begin(f->target,width,height);
    if(drawn) {
        // The colour is stored as written, whatever sRGB state the caller left.
        const bool previous=gs_framebuffer_srgb_enabled();
        gs_enable_framebuffer_srgb(false);
        unsigned rgb=atomic_load(&f->color);struct vec4 colour;
        vec4_set(&colour,((rgb>>16)&0xff)/255.f,((rgb>>8)&0xff)/255.f,(rgb&0xff)/255.f,1.f);
        if(child)vec4_set(&colour,0.f,0.f,0.f,1.f);
        gs_clear(GS_CLEAR_COLOR,&colour,0.f,0);
        gs_enable_framebuffer_srgb(previous);
        gs_ortho(0.f,(float)width,0.f,(float)height,-100.f,100.f);
        uint32_t cw=child ? obs_source_get_width(child):0,ch=child ? obs_source_get_height(child):0;
        if(cw && ch && cw<=8192 && ch<=8192) {
            // Cover: fill the whole source rectangle, crop the overflow, keep the aspect.
            float scale=fmaxf((float)width/cw,(float)height/ch);
            gs_blend_function(GS_BLEND_ONE,GS_BLEND_INVSRCALPHA);
            gs_matrix_push();
            gs_matrix_translate3f((width-cw*scale)*.5f,(height-ch*scale)*.5f,0.f);gs_matrix_scale3f(scale,scale,1.f);
            obs_source_video_render(child);
            gs_matrix_pop();
        }
        // The chain so far, premultiplied, over the background.
        gs_blend_function(GS_BLEND_ONE,GS_BLEND_INVSRCALPHA);
        obs_source_process_filter_end(f->context,plain,width,height);
        gs_texrender_end(f->target);
    }
    gs_blend_state_pop();
    if(child)obs_source_release(child);
    gs_texture_t *texture=drawn ? gs_texrender_get_texture(f->target):NULL;
    if(!texture)return;
    vb_draw(texture,plain,gs_effect_get_param_by_name(plain,"image"),"Draw",width,height);
    atomic_fetch_add(&f->frames,1);
}
static struct obs_source_info backdrop_filter_info={.id="motive_backdrop_filter",.type=OBS_SOURCE_TYPE_FILTER,
    .output_flags=OBS_SOURCE_VIDEO,.get_name=backdrop_name,.create=backdrop_create,.destroy=backdrop_destroy,
    .update=backdrop_update,.get_defaults=backdrop_defaults,.video_render=backdrop_render};
static NSDictionary *backdrop_state(obs_source_t *filter) {
    backdrop_filter *f=obs_obj_get_data(filter);
    if(!f)return @{};
    pthread_mutex_lock(&f->lock);
    obs_source_t *child=f->child ? obs_source_get_ref(f->child):NULL;int mode=f->mode;
    pthread_mutex_unlock(&f->lock);
    NSDictionary *state=@{@"mode":mode==BACKDROP_IMAGE ? @"image":mode==BACKDROP_VIDEO ? @"video":@"color",
        @"frames":@(atomic_load(&f->frames)),@"media_loaded":child ? @YES:@NO,
        @"media_width":@(child ? obs_source_get_width(child):0),@"media_height":@(child ? obs_source_get_height(child):0)};
    if(child)obs_source_release(child);
    return state;
}
static void virtual_background_register(void) {
    obs_register_source(&segmentation_filter_info);obs_register_source(&backdrop_filter_info);
}
/* One unfiltered frame of a source, scaled to `width` x `height` BGRA, for
 * key colour detection. The chain is switched off only while the graphics
 * lock is held, so the render thread never draws that state. */
bool motive_source_probe(motive_engine *e,const char *source_id,uint8_t *dest,uint32_t width,uint32_t height) {
    e->error[0]=0;
    visual_source *source=NULL;
    for(size_t i=0;i<e->visual_count;i++) if(!strcmp(e->visuals[i]->id,source_id))source=e->visuals[i];
    if(!source || !source->source) {snprintf(e->error,sizeof(e->error),"SOURCE_UNAVAILABLE");return false;}
    if(!dest || width<16 || height<16 || width>1024 || height>1024) {snprintf(e->error,sizeof(e->error),"INVALID_PROBE_SIZE");return false;}
    bool ok=false;
    obs_enter_graphics();
    uint32_t base_width=obs_source_get_base_width(source->source),base_height=obs_source_get_base_height(source->source);
    gs_texrender_t *render=gs_texrender_create(GS_BGRA,GS_ZS_NONE);
    gs_stagesurf_t *stage=gs_stagesurface_create(width,height,GS_BGRA);
    if(!base_width || !base_height)snprintf(e->error,sizeof(e->error),"SOURCE_NOT_READY: the source has no frame yet");
    else if(!render || !stage)snprintf(e->error,sizeof(e->error),"PROBE_UNAVAILABLE");
    else {
        bool was[MOTIVE_MAX_FILTERS];
        for(size_t i=0;i<source->filter_count;i++) {
            was[i]=obs_source_enabled(source->filters[i].filter);
            if(was[i])obs_source_set_enabled(source->filters[i].filter,false);
        }
        if(gs_texrender_begin(render,width,height)) {
            struct vec4 clear;vec4_zero(&clear);gs_clear(GS_CLEAR_COLOR,&clear,0.f,0);
            gs_ortho(0.f,(float)base_width,0.f,(float)base_height,-100.f,100.f);
            gs_blend_state_push();gs_blend_function(GS_BLEND_ONE,GS_BLEND_ZERO);
            obs_source_video_render(source->source);
            gs_blend_state_pop();
            gs_texrender_end(render);
            uint8_t *pixels=NULL;uint32_t linesize=0;
            gs_stage_texture(stage,gs_texrender_get_texture(render));
            if(gs_stagesurface_map(stage,&pixels,&linesize)) {
                for(uint32_t y=0;y<height;y++)memcpy(dest+(size_t)y*width*4,pixels+(size_t)y*linesize,(size_t)width*4);
                gs_stagesurface_unmap(stage);ok=true;
            }
        }
        for(size_t i=0;i<source->filter_count;i++)
            if(was[i])obs_source_set_enabled(source->filters[i].filter,true);
        if(!ok)snprintf(e->error,sizeof(e->error),"PROBE_UNAVAILABLE");
    }
    gs_texrender_destroy(render);gs_stagesurface_destroy(stage);
    obs_leave_graphics();
    return ok;
}
