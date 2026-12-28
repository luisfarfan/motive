/* The process activity Motive holds while it is producing.
 *
 * macOS throttles an app nobody can see (hidden, covered, behind a locked
 * screen): every thread drops to the lowest priority band and its timers are
 * delayed. That suits an idle studio and breaks one that is capturing or
 * writing. A process activity tells macOS which of the two this is.
 *
 * Level 1, a capture is live on stage: user initiated and latency critical,
 * so the app is not throttled; the Mac may still go to sleep when idle.
 * Level 2, a recording, a stream or the replay buffer is running: the same,
 * and the Mac does not go to sleep when idle (NSActivityUserInitiated
 * includes NSActivityIdleSystemSleepDisabled). The display may still sleep.
 *
 * Owner thread only: the core states the level once a second
 * (src/process_activity.rs). Each output also keeps its own activity from
 * encoder preparation to the end of its workers (output-slots.inc); this one
 * adds the capture case and the idle sleep rule on top. */
#import <Foundation/Foundation.h>

static id<NSObject> held;
static int held_level;

void motive_process_activity(int level) {
    if (level < 0 || level > 2 || level == held_level) return;
    @autoreleasepool {
        NSProcessInfo *process = NSProcessInfo.processInfo;
        id<NSObject> next = nil;
        if (level == 1)
            next = [process beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical
                                              reason:@"Motive: live capture on stage"];
        else if (level == 2)
            next = [process beginActivityWithOptions:NSActivityUserInitiated | NSActivityLatencyCritical
                                              reason:@"Motive: recording, stream or replay buffer"];
        /* The next one begins before the previous one ends: between two busy
         * levels there is no moment without an activity. */
        if (held) [process endActivity:held];
        held = next;
        held_level = level;
    }
}
