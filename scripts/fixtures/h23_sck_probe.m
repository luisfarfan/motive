/* H23: bare ScreenCaptureKit observer of ONE window owned by a MOTIVE fixture.
 * No OBS, libobs or MOTIVE code in this process: whatever stops here stops in
 * macOS, before any OBS module. Same filter/interval/queue as OBS 33.0.1.
 * Never requests permission, lists titles, saves pixels or changes focus.
 * It decodes the fixture's 16-bit counter, so freshness is content, not age. */
#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <stdlib.h>

static NSString *const names[]={@"complete",@"idle",@"blank",@"suspended",@"started",@"stopped"};
static NSTimeInterval now(void) {return NSProcessInfo.processInfo.systemUptime;}
static void emit(NSDictionary *event) {
    NSMutableDictionary *row=[event mutableCopy];row[@"uptime_s"]=@(now());
    NSData *json=[NSJSONSerialization dataWithJSONObject:row options:0 error:nil];
    @synchronized(names[0]) {if(json){fwrite(json.bytes,1,json.length,stdout);fputc('\n',stdout);fflush(stdout);}}
}
@interface Probe : NSObject <SCStreamOutput,SCStreamDelegate>
@property BOOL h21;
@property int status;
@property long counter;
@property uint64_t callbacks,surfaces,invalidCounters;
@property NSTimeInterval lastSurface,lastAdvance;
@property NSMutableDictionary *counts;
@property NSDictionary *geometry;
@end
@implementation Probe
/* Painted area of the surface (alpha > 0). The attachments may still announce
 * the full window while macOS paints it reduced, so measure pixels instead. */
- (CGRect)painted:(CVPixelBufferRef)buffer {
    CVPixelBufferLockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly);
    const uint8_t *base=CVPixelBufferGetBaseAddress(buffer);
    size_t stride=CVPixelBufferGetBytesPerRow(buffer),w=CVPixelBufferGetWidth(buffer),h=CVPixelBufferGetHeight(buffer);
    size_t x0=w,y0=h,x1=0,y1=0;
    for(size_t y=0;y<h;y+=2)for(size_t x=0;x<w;x+=2)if(base[y*stride+x*4+3]>200) {
        x0=MIN(x0,x);x1=MAX(x1,x+2);y0=MIN(y0,y);y1=MAX(y1,y+2);}
    CVPixelBufferUnlockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly);
    return x1>x0?CGRectMake(x0,y0,x1-x0,y1-y0):CGRectZero;
}
- (long)decode:(CVPixelBufferRef)buffer content:(CGRect)r {
    CVPixelBufferLockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly);
    const uint8_t *base=CVPixelBufferGetBaseAddress(buffer);
    size_t stride=CVPixelBufferGetBytesPerRow(buffer),w=CVPixelBufferGetWidth(buffer),h=CVPixelBufferGetHeight(buffer);
    long value=0;
    for(unsigned bit=0;bit<16 && value>=0;bit++) {
        // Fixture content is bottom-aligned; the title bar is the remainder.
        double x=_h21 ? r.origin.x+r.size.width*(0.07+bit*0.055) : r.origin.x+r.size.width*(39+36*bit)/680.0;
        double contentHeight=_h21 ? r.size.width*240/600 : r.size.width*240/680;
        double y=CGRectGetMaxY(r)-contentHeight*(_h21 ? 0.275 : 48.0/240);
        if(x<0 || y<0 || x>=w || y>=h) {value=-1;break;}
        const uint8_t *p=base+(size_t)y*stride+(size_t)x*4;
        int luma=(p[0]+p[1]+p[2])/3;
        if(luma>=190)value|=1L<<bit; else if(luma>40)value=-1;
    }
    CVPixelBufferUnlockBaseAddress(buffer,kCVPixelBufferLock_ReadOnly);
    return value;
}
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    (void)stream;if(type!=SCStreamOutputTypeScreen)return;
    @synchronized(self) {
        _callbacks++;
        NSArray *attachments=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
        NSDictionary *info=attachments.firstObject;NSNumber *raw=info[SCStreamFrameInfoStatus];
        int status=raw?raw.intValue:-1;
        NSString *name=status>=0&&status<6?names[status]:@"unknown";
        _counts[name]=@([_counts[name] unsignedLongLongValue]+1);
        CVPixelBufferRef buffer=CMSampleBufferGetImageBuffer(sample);
        if(status!=_status) {
            // Edge log: every status change with its own timestamps.
            CMTime pts=CMSampleBufferGetPresentationTimeStamp(sample);
            emit(@{@"event":@"status",@"from":_status>=0&&_status<6?names[_status]:@"none",@"to":name,
                @"pts_s":CMTIME_IS_NUMERIC(pts)?@(CMTimeGetSeconds(pts)):NSNull.null,
                @"image":@(buffer!=NULL),@"surfaces_before":@(_surfaces),@"counter_before":@(_counter)});
            _status=status;
        }
        if(!buffer)return;
        _surfaces++;_lastSurface=now();
        CGRect rect=CGRectZero;
        if(info[SCStreamFrameInfoContentRect])CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)info[SCStreamFrameInfoContentRect],&rect);
        double scale=[info[SCStreamFrameInfoScaleFactor] doubleValue]?:1,contentScale=[info[SCStreamFrameInfoContentScale] doubleValue]?:1;
        CGRect painted=[self painted:buffer];
        _geometry=@{@"painted":@[@(painted.origin.x),@(painted.origin.y),@(painted.size.width),@(painted.size.height)],
            @"surface":@[@(CVPixelBufferGetWidth(buffer)),@(CVPixelBufferGetHeight(buffer))],
            @"content":@[@(rect.origin.x),@(rect.origin.y),@(rect.size.width),@(rect.size.height)],
            @"scale":@(scale),@"content_scale":@(contentScale)};
        CGRect pixels=CGRectMake(rect.origin.x*scale,rect.origin.y*scale,rect.size.width*scale,rect.size.height*scale);
        long value=painted.size.width>40?[self decode:buffer content:painted]:-1;(void)pixels;
        if(value<0)_invalidCounters++;
        else if(value!=_counter) {_counter=value;_lastAdvance=now();}
    }
}
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;emit(@{@"event":@"did_stop",@"code":@(error.code),@"sck_domain":@([error.domain isEqual:SCStreamErrorDomain])});
}
- (void)outputVideoEffectDidStopForStream:(SCStream *)stream {(void)stream;}
- (void)streamDidBecomeActive:(SCStream *)stream {(void)stream;emit(@{@"event":@"did_become_active"});}
- (void)streamDidBecomeInactive:(SCStream *)stream {(void)stream;emit(@{@"event":@"did_become_inactive"});}
@end
static NSDictionary *window_metadata(CGWindowID window,pid_t owner) {
    CFArrayRef array=CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow,window);NSDictionary *own=nil;
    for(NSDictionary *item in (__bridge NSArray *)array)
        if([item[(__bridge id)kCGWindowOwnerPID] intValue]==owner && [item[(__bridge id)kCGWindowNumber] unsignedIntValue]==window)
            own=@{@"on_screen":item[(__bridge id)kCGWindowIsOnscreen]?:@NO,@"bounds":item[(__bridge id)kCGWindowBounds]?:NSNull.null,
                @"layer":item[(__bridge id)kCGWindowLayer]?:NSNull.null,@"alpha":item[(__bridge id)kCGWindowAlpha]?:NSNull.null};
    if(array)CFRelease(array);
    return own;
}
int main(int argc,const char **argv) {
    @autoreleasepool {
        if(argc!=5) {fprintf(stderr,"Usage: h23_sck_probe OWNER_PID WINDOW_ID h14|h21 SECONDS\n");return 2;}
        // Window server connection only: no Dock icon, window or activation.
        [NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyProhibited];
        pid_t owner=atoi(argv[1]);CGWindowID window=(CGWindowID)strtoul(argv[2],NULL,10);
        double seconds=MIN(300,atof(argv[4]));
        // Only MOTIVE's own fixtures can be captured by this tool.
        NSString *bundle=[NSRunningApplication runningApplicationWithProcessIdentifier:owner].bundleIdentifier;
        if(![@[@"local.motive.collectionfixture",@"local.motive.h21capturefixture"] containsObject:bundle?:@""]) {
            emit(@{@"event":@"refused",@"reason":@"NOT_A_MOTIVE_FIXTURE"});return 3;}
        if(!CGPreflightScreenCaptureAccess()) {emit(@{@"event":@"refused",@"reason":@"SCREEN_PERMISSION_DENIED"});return 4;}
        Probe *probe=[Probe new];probe.h21=!strcmp(argv[3],"h21");probe.status=-1;probe.counter=-1;probe.counts=[NSMutableDictionary new];
        dispatch_semaphore_t ready=dispatch_semaphore_create(0);__block SCWindow *target=nil;
        [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:NO completionHandler:^(SCShareableContent *content,NSError *error) {
            (void)error;for(SCWindow *item in content.windows)if(item.windowID==window && item.owningApplication.processID==owner)target=item;
            dispatch_semaphore_signal(ready);}];
        dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,10*NSEC_PER_SEC));
        if(!target || target.frame.size.width<1) {emit(@{@"event":@"refused",@"reason":@"WINDOW_UNAVAILABLE"});return 5;}
        SCContentFilter *filter=[[SCContentFilter alloc] initWithDesktopIndependentWindow:target];
        SCStreamConfiguration *config=[SCStreamConfiguration new];
        config.width=(size_t)target.frame.size.width;config.height=(size_t)target.frame.size.height;
        config.queueDepth=8;config.showsCursor=NO;config.minimumFrameInterval=CMTimeMake(27,900); // 0.9 / 30 fps
        config.pixelFormat=kCVPixelFormatType_32BGRA;
        SCStream *stream=[[SCStream alloc] initWithFilter:filter configuration:config delegate:probe];NSError *error=nil;
        [stream addStreamOutput:probe type:SCStreamOutputTypeScreen sampleHandlerQueue:nil error:&error];
        __block NSError *failure=error;
        [stream startCaptureWithCompletionHandler:^(NSError *e) {failure=e;dispatch_semaphore_signal(ready);}];
        dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,10*NSEC_PER_SEC));
        emit(@{@"event":@"started",@"pid":@(getpid()),@"error":failure?@(failure.code):NSNull.null,@"frame":@[@(target.frame.size.width),@(target.frame.size.height)]});
        if(failure)return 6;
        NSTimeInterval end=now()+seconds;NSDictionary *previous=nil;
        while(now()<end) {
            // The run loop keeps NSWorkspace.frontmostApplication current.
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.1]];
            NSDictionary *meta=window_metadata(window,owner);
            NSNumber *front=@(NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier);
            NSDictionary *row;
            @synchronized(probe) {
                row=@{@"event":@"sample",@"status":probe.status>=0&&probe.status<6?names[probe.status]:@"none",@"counter":@(probe.counter),
                    @"callbacks":@(probe.callbacks),@"surfaces":@(probe.surfaces),@"invalid_counters":@(probe.invalidCounters),
                    @"surface_age_s":probe.lastSurface?@(now()-probe.lastSurface):NSNull.null,
                    @"content_age_s":probe.lastAdvance?@(now()-probe.lastAdvance):NSNull.null,
                    @"counts":[probe.counts copy],@"geometry":probe.geometry?:NSNull.null,@"frontmost_pid":front,@"window":meta?:NSNull.null};
            }
            emit(row);
            if(previous!=meta && ![previous isEqual:meta])emit(@{@"event":@"window_changed",@"window":meta?:NSNull.null});
            previous=meta;
        }
        [stream stopCaptureWithCompletionHandler:^(NSError *e) {(void)e;dispatch_semaphore_signal(ready);}];
        dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,5*NSEC_PER_SEC));
        emit(@{@"event":@"finished"});
    }
    return 0;
}
