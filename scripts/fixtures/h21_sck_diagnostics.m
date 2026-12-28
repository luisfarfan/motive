/* Instrument contract only: synthetic CMSampleBuffers, no SCStream or capture. */
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreVideo/CoreVideo.h>
#include "sck-diagnostics.h"
#include <assert.h>

static CMSampleBufferRef sample(int status, int64_t pts) {
    CVPixelBufferRef pixel = NULL;
    NSDictionary *attrs = @{(id)kCVPixelBufferIOSurfacePropertiesKey:@{}};
    assert(CVPixelBufferCreate(kCFAllocatorDefault, 8, 8, kCVPixelFormatType_32BGRA,
                              (CFDictionaryRef)attrs, &pixel) == kCVReturnSuccess);
    CMVideoFormatDescriptionRef format = NULL;
    assert(CMVideoFormatDescriptionCreateForImageBuffer(NULL, pixel, &format) == noErr);
    CMSampleTimingInfo timing = {CMTimeMake(1,30), CMTimeMake(pts,30), kCMTimeInvalid};
    CMSampleBufferRef result = NULL;
    assert(CMSampleBufferCreateReadyWithImageBuffer(NULL, pixel, format, &timing, &result) == noErr);
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(result, true);
    CFDictionarySetValue((CFMutableDictionaryRef)CFArrayGetValueAtIndex(attachments,0),
                         SCStreamFrameInfoStatus, (CFNumberRef)@(status));
    CFRelease(format); CVPixelBufferRelease(pixel);
    return result;
}
static CMSampleBufferRef picture(OSType format, size_t width, size_t height, int x, int alpha) {
    CVPixelBufferRef pixel = NULL;
    NSDictionary *attrs = @{(id)kCVPixelBufferIOSurfacePropertiesKey:@{}};
    assert(CVPixelBufferCreate(kCFAllocatorDefault, width, height, format, (CFDictionaryRef)attrs, &pixel) == kCVReturnSuccess);
    CVPixelBufferLockBaseAddress(pixel, 0);
    uint8_t *base = CVPixelBufferGetBaseAddress(pixel); size_t stride = CVPixelBufferGetBytesPerRow(pixel);
    memset(base, 0, stride*height);
    // A 4x4 mark that the coarse grid misses: only the finer pass can find it.
    if (x >= 0) for (int j=0;j<4;j++) for (int i=0;i<4;i++) {
        if (format == kCVPixelFormatType_64RGBAHalf) ((__fp16 *)(base+(5+j)*stride))[(x+i)*4+3] = alpha/255.0f;
        else base[(5+j)*stride+(x+i)*4+3] = (uint8_t)alpha;
    }
    CVPixelBufferUnlockBaseAddress(pixel, 0);
    CMVideoFormatDescriptionRef description = NULL;
    assert(CMVideoFormatDescriptionCreateForImageBuffer(NULL, pixel, &description) == noErr);
    CMSampleTimingInfo timing = {CMTimeMake(1,30), CMTimeMake(1,30), kCMTimeInvalid};
    CMSampleBufferRef result = NULL;
    assert(CMSampleBufferCreateReadyWithImageBuffer(NULL, pixel, description, &timing, &result) == noErr);
    CFRelease(description); CVPixelBufferRelease(pixel);
    return result;
}
static int seen(OSType format, int x, int alpha) {
    motive_sck_diagnostics d; motive_sck_diagnostics_init(&d);
    CMSampleBufferRef s = picture(format, 600, 272, x, alpha);
    motive_sck_diagnostics_sample(&d, s); CFRelease(s);
    assert((atomic_load(&d.picture_empty_since_ns) != 0) == (atomic_load(&d.picture) == 0));
    return atomic_load(&d.picture);
}
static void test_picture(void) {
    OSType formats[] = {kCVPixelFormatType_64RGBAHalf, kCVPixelFormatType_32BGRA};
    for (unsigned i=0;i<2;i++) {
        assert(seen(formats[i], -1, 0) == 0);
        assert(seen(formats[i], 21, 255) == 1);
        assert(seen(formats[i], 21, 4) == 0);
    }
    motive_sck_diagnostics d; motive_sck_diagnostics_init(&d);
    CMSampleBufferRef empty = picture(formats[0], 64, 64, -1, 0), full = picture(formats[0], 64, 64, 21, 255);
    motive_sck_diagnostics_sample(&d, empty);
    uint64_t since = atomic_load(&d.picture_empty_since_ns);
    atomic_store(&d.picture_checked_ns, 1); motive_sck_diagnostics_sample(&d, empty);
    assert(since && atomic_load(&d.picture_empty_since_ns) == since);
    motive_sck_diagnostics_sample(&d, full); assert(atomic_load(&d.picture) == 0); // throttled
    atomic_store(&d.picture_checked_ns, 1); motive_sck_diagnostics_sample(&d, full);
    assert(atomic_load(&d.picture) == 1 && !atomic_load(&d.picture_empty_since_ns));
    CFRelease(empty); CFRelease(full);
}
int main(void) {
    @autoreleasepool {
        motive_sck_diagnostics d;
        motive_sck_diagnostics_init(&d);
        assert(atomic_load(&d.status)==-1 && atomic_load(&d.status_changes)==0);
        int states[] = {SCFrameStatusComplete, SCFrameStatusIdle, SCFrameStatusSuspended,
                        SCFrameStatusSuspended, SCFrameStatusComplete, SCFrameStatusStopped};
        uint64_t suspension_start=0, suspension_seen=0;
        for (unsigned i=0;i<sizeof(states)/sizeof(states[0]);i++) {
            CMSampleBufferRef s=sample(states[i],i);
            motive_sck_diagnostics_sample(&d,s); CFRelease(s);
            assert(atomic_load(&d.status)==states[i]);
            assert(atomic_load(&d.status_last_seen_ns[states[i]])>0);
            if(i==2) suspension_start=atomic_load(&d.status_changed_ns);
            if(i==3) {
                assert(atomic_load(&d.status_changed_ns)==suspension_start);
                suspension_seen=atomic_load(&d.status_last_seen_ns[SCFrameStatusSuspended]);
            }
            if(i==4) {
                assert(atomic_load(&d.status_last_seen_ns[SCFrameStatusSuspended])==suspension_seen);
                assert(atomic_load(&d.status_last_seen_ns[SCFrameStatusComplete])>=suspension_seen);
            }
        }
        assert(atomic_load(&d.callbacks)==6 && atomic_load(&d.status_changes)==5);
        assert(atomic_load(&d.statuses[SCFrameStatusSuspended])==2);
        assert(atomic_load(&d.status_last_seen_ns[SCFrameStatusBlank])==0);
        motive_sck_diagnostics_sample(&d,NULL);
        assert(atomic_load(&d.invalid_samples)==1 && atomic_load(&d.status_changes)==5);
        motive_sck_diagnostics_error(&d,-3817);
        motive_sck_diagnostics_phase(&d,4);
        assert(atomic_load(&d.last_error_code)==-3817 && atomic_load(&d.phase)==4);
        test_picture();
        puts("PASS: SCK diagnostic scalar history; no physical/lifetime claim");
    }
    return 0;
}
