#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreVideo/CoreVideo.h>
#include <util/platform.h>
#include "sck-diagnostics.h"

/* Callback observations are individually atomic. A query is not an atomic
 * snapshot of the stream, and presentation timestamps are observations of the
 * OBS tick, never a replacement media clock or proof of pixel freshness. */
static id age_ms(uint64_t now, uint64_t then) {
    return then && now >= then ? @((now-then)/1000000.0) : [NSNull null];
}
/* Largest alpha (0..255) found on a grid of one pixel every `step` in each
 * direction, stopping at the first clearly painted one. -1 when unreadable. */
#define PICTURE_PAINTED_ALPHA 8
static int picture_alpha(CVPixelBufferRef buffer,size_t step) {
    OSType format=CVPixelBufferGetPixelFormatType(buffer);
    bool half=format==kCVPixelFormatType_64RGBAHalf;
    if(!half && format!=kCVPixelFormatType_32BGRA)return -1;
    if(CVPixelBufferLockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly)!=kCVReturnSuccess)return -1;
    const uint8_t *base=CVPixelBufferGetBaseAddress(buffer);
    size_t stride=CVPixelBufferGetBytesPerRow(buffer),w=CVPixelBufferGetWidth(buffer),h=CVPixelBufferGetHeight(buffer);
    int best=base ? 0:-1;
    for(size_t y=0;base && y<h && best<=PICTURE_PAINTED_ALPHA;y+=step)
        for(size_t x=0;x<w && best<=PICTURE_PAINTED_ALPHA;x+=step) {
            int alpha=half ? (int)(((const __fp16 *)(base+y*stride))[x*4+3]*255.0f+0.5f):base[y*stride+x*4+3];
            if(alpha>best)best=alpha;
        }
    CVPixelBufferUnlockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly);
    return best;
}
static void observe_picture(motive_sck_diagnostics *d,CVPixelBufferRef buffer,uint64_t now) {
    uint64_t checked=atomic_load(&d->picture_checked_ns);
    if(checked && now-checked<250000000ULL)return;
    atomic_store(&d->picture_checked_ns,now);
    // A painted window ends at the first pixels. Only an apparently empty one
    // is read again on a finer grid, so small content is not called missing.
    int alpha=picture_alpha(buffer,16);
    if(alpha>=0 && alpha<=PICTURE_PAINTED_ALPHA)alpha=picture_alpha(buffer,2);
    int picture=alpha<0 ? -1:alpha>PICTURE_PAINTED_ALPHA;
    if(picture)atomic_store(&d->picture_empty_since_ns,0);
    else if(!atomic_load(&d->picture_empty_since_ns))atomic_store(&d->picture_empty_since_ns,now);
    atomic_store(&d->picture_max_alpha,alpha);atomic_store(&d->picture,picture);
}
static void diagnostics_query(void *data, calldata_t *params) {
    motive_sck_diagnostics *d=data;
    uint64_t now=os_gettime_ns(), surfaces=atomic_load(&d->surfaces);
    uint64_t first=atomic_load(&d->first_surface_ns), last=atomic_load(&d->last_surface_ns);
    int status=atomic_load(&d->status),phase=atomic_load(&d->phase),picture=atomic_load(&d->picture);
    NSArray *statuses=@[@"complete",@"idle",@"blank",@"suspended",@"started",@"stopped"];
    NSArray *phases=@[@"created",@"starting",@"running",@"stopping",@"failed"];
    NSMutableDictionary *counts=[NSMutableDictionary dictionary];
    NSMutableDictionary *last_seen=[NSMutableDictionary dictionary];
    for (unsigned i=0;i<6;i++) counts[statuses[i]]=@(atomic_load(&d->statuses[i]));
    for (unsigned i=0;i<6;i++) last_seen[statuses[i]]=@(atomic_load(&d->status_last_seen_ns[i]));
    NSDictionary *snapshot=@{
        @"version":@1,@"instrument":@"obs33_sck_callback_and_tick",
        @"phase":phase>=0 && phase<5 ? phases[phase]:@"unknown",
        @"sample_status":status>=0 && status<6 ? statuses[status]:@"unknown",
        @"user_stopped":@(atomic_load(&d->user_stopped)),
        @"status_counts":counts,@"created_ns":@(atomic_load(&d->created_ns)),
        // Scalar observations only; queries may overlap a status transition.
        // These retain a transient event even when control polling misses it.
        @"status_last_seen_ns":last_seen,
        @"sample_status_since_ns":@(atomic_load(&d->status_changed_ns)),
        @"status_changes":@(atomic_load(&d->status_changes)),
        @"callbacks":@(atomic_load(&d->callbacks)),@"surface_samples":@(surfaces),
        @"last_callback_ns":@(atomic_load(&d->last_callback_ns)),
        @"callback_age_ms":age_ms(now,atomic_load(&d->last_callback_ns)),
        @"last_surface_ns":@(last),@"surface_age_ms":age_ms(now,last),
        @"last_pts_ns":@(atomic_load(&d->last_pts_ns)),
        @"surface_id":@(atomic_load(&d->surface_id)),
        @"surface_fps_lifetime":surfaces>1 && last>first ? @((surfaces-1)*1e9/(last-first)):[NSNull null],
        @"consumed_surface_samples":@(atomic_load(&d->presentations)),
        @"last_consumed_surface_ns":@(atomic_load(&d->last_presentation_ns)),
        @"consumption_age_ms":age_ms(now,atomic_load(&d->last_presentation_ns)),
        @"consumed_surface_id":@(atomic_load(&d->presented_surface_id)),
        @"consumed_pts_hint_ns":@(atomic_load(&d->presented_pts_ns)),
        @"texture_bind_attempts":@(atomic_load(&d->texture_bind_attempts)),
        @"renders_with_texture":@(atomic_load(&d->renders)),
        @"last_render_ns":@(atomic_load(&d->last_render_ns)),
        @"missing_images":@(atomic_load(&d->missing_images)),
        @"invalid_samples":@(atomic_load(&d->invalid_samples)),
        @"pts_repeats":@(atomic_load(&d->pts_repeats)),
        @"pts_regressions":@(atomic_load(&d->pts_regressions)),
        @"errors":@(atomic_load(&d->errors)),
        @"last_error_code":@(atomic_load(&d->last_error_code)),
        @"last_error_ns":@(atomic_load(&d->last_error_ns)),
        // Whether anything is painted, never whether the content is fresh.
        @"picture":picture<0 ? @"unobserved":picture ? @"painted":@"empty",
        @"picture_empty_ms":picture ? [NSNull null]:age_ms(now,atomic_load(&d->picture_empty_since_ns)),
        @"picture_max_alpha":picture ? [NSNull null]:@(atomic_load(&d->picture_max_alpha)),
        @"pixels_verified":@NO,@"snapshot_atomic":@NO
    };
    NSData *json=[NSJSONSerialization dataWithJSONObject:snapshot options:0 error:nil];
    NSString *text=[[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding];
    calldata_set_string(params,"json",text.UTF8String);
    [text release];
}
void motive_sck_diagnostics_init(motive_sck_diagnostics *d) {
    /* calloc owns zero initialization; explicit init for every atomic object. */
#define INIT(field) atomic_init(&d->field,0)
    INIT(created_ns);INIT(callbacks);INIT(last_callback_ns);INIT(surfaces);
    INIT(first_surface_ns);INIT(last_surface_ns);INIT(presentations);INIT(last_presentation_ns);
    INIT(texture_bind_attempts);INIT(renders);INIT(last_render_ns);
    INIT(missing_images);INIT(invalid_samples);INIT(pts_repeats);INIT(pts_regressions);
    INIT(errors);INIT(last_error_ns);INIT(last_error_code);INIT(surface_id);INIT(presented_surface_id);
    INIT(phase);
    INIT(status_changed_ns);INIT(status_changes);
    INIT(user_stopped);INIT(picture_checked_ns);INIT(picture_empty_since_ns);
#undef INIT
    atomic_init(&d->last_pts_ns,-1);atomic_init(&d->presented_pts_ns,-1);atomic_init(&d->status,-1);
    atomic_init(&d->picture,-1);atomic_init(&d->picture_max_alpha,-1);
    for(unsigned i=0;i<6;i++) {
        atomic_init(&d->statuses[i],0);
        atomic_init(&d->status_last_seen_ns[i],0);
    }
    atomic_store(&d->created_ns,os_gettime_ns());
}
void motive_sck_diagnostics_register(motive_sck_diagnostics *d,obs_source_t *source) {
    // OBS can retain a source whose create callback failed. Register only after
    // successful capture creation so its proc never retains a freed context.
    proc_handler_add(obs_source_get_proc_handler(source),"void motive_capture_diagnostics(out string json)",diagnostics_query,d);
}
void motive_sck_diagnostics_phase(motive_sck_diagnostics *d,int phase) {
    atomic_store(&d->phase,phase);
}
void motive_sck_diagnostics_error(motive_sck_diagnostics *d,int64_t code) {
    atomic_fetch_add(&d->errors,1);atomic_store(&d->last_error_code,code);
    atomic_store(&d->last_error_ns,os_gettime_ns());
}
void motive_sck_diagnostics_sample(motive_sck_diagnostics *d,CMSampleBufferRef sample) {
    uint64_t now=os_gettime_ns();atomic_fetch_add(&d->callbacks,1);
    atomic_store(&d->last_callback_ns,now);
    if(!sample || !CMSampleBufferIsValid(sample)) {
        atomic_fetch_add(&d->invalid_samples,1);return;
    }
    CFArrayRef attachments=CMSampleBufferGetSampleAttachmentsArray(sample,false);
    int status=-1;
    if(attachments && CFArrayGetCount(attachments)>0) {
        CFDictionaryRef entry=CFArrayGetValueAtIndex(attachments,0);
        CFTypeRef value=entry ? CFDictionaryGetValue(entry,SCStreamFrameInfoStatus):NULL;
        if(value && CFGetTypeID(value)==CFNumberGetTypeID())CFNumberGetValue(value,kCFNumberIntType,&status);
    }
    if(atomic_exchange(&d->status,status)!=status) {
        atomic_store(&d->status_changed_ns,now);
        atomic_fetch_add(&d->status_changes,1);
    }
    if(status>=0 && status<6) {
        atomic_fetch_add(&d->statuses[status],1);
        atomic_store(&d->status_last_seen_ns[status],now);
    }
    CMTime pts=CMSampleBufferGetPresentationTimeStamp(sample);
    if(CMTIME_IS_NUMERIC(pts) && pts.timescale>0) {
        int64_t ns=CMTimeConvertScale(pts,1000000000,kCMTimeRoundingMethod_Default).value;
        int64_t prior=atomic_exchange(&d->last_pts_ns,ns);
        if(prior>=0 && ns==prior)atomic_fetch_add(&d->pts_repeats,1);
        if(prior>=0 && ns<prior)atomic_fetch_add(&d->pts_regressions,1);
    }
    CVPixelBufferRef buffer=CMSampleBufferGetImageBuffer(sample);
    IOSurfaceRef surface=buffer ? CVPixelBufferGetIOSurface(buffer):NULL;
    if(!surface) {atomic_fetch_add(&d->missing_images,1);return;}
    uint64_t count=atomic_fetch_add(&d->surfaces,1);
    if(!count)atomic_store(&d->first_surface_ns,now);
    atomic_store(&d->surface_id,IOSurfaceGetID(surface));atomic_store(&d->last_surface_ns,now);
    observe_picture(d,buffer,now);
}
void motive_sck_diagnostics_present(motive_sck_diagnostics *d,IOSurfaceRef surface) {
    if(!surface)return;
    atomic_fetch_add(&d->presentations,1);atomic_store(&d->last_presentation_ns,os_gettime_ns());
    atomic_store(&d->presented_surface_id,IOSurfaceGetID(surface));
    /* The callback can publish another surface concurrently: explicitly a hint. */
    atomic_store(&d->presented_pts_ns,atomic_load(&d->last_pts_ns));
}
void motive_sck_diagnostics_render(motive_sck_diagnostics *d) {
    atomic_fetch_add(&d->renders,1);atomic_store(&d->last_render_ns,os_gettime_ns());
}
