#import <AppKit/AppKit.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <time.h>

/* Public AppKit termination policy. No libobs, GPUI state, main-thread waits,
 * method replacement, private selectors, or private delegate class knowledge.
 * GPUI's on_app_quit is a non-cancellable final notification (200 ms timeout);
 * media shutdown must finish before that notification is allowed to run.
 * AppKit: https://developer.apple.com/documentation/appkit/nsapplicationdelegate
 * Supported request paths: app menu, Cmd-Q, window close and ordinary Dock Quit.
 * Forced process termination and logout/shutdown behavior are not guaranteed.
 * Pinned GPUI macOS 0.3.12 delegate audit: delegate reads for menus and system
 * observers dispatch selectors; teardown reads framework-specific state from
 * the original identity, hence restoration before the final quit request. */
static atomic_bool quit_requested;
static atomic_bool quit_authorized;
static atomic_bool termination_requested;

@interface MotiveTerminationDelegate : NSObject <NSApplicationDelegate>
@property(nonatomic, strong) id<NSApplicationDelegate> originalDelegate;
@end

@implementation MotiveTerminationDelegate
- (BOOL)respondsToSelector:(SEL)selector {
    return [super respondsToSelector:selector] || [self.originalDelegate respondsToSelector:selector];
}
- (id)forwardingTargetForSelector:(SEL)selector {
    if ([self.originalDelegate respondsToSelector:selector]) return self.originalDelegate;
    return [super forwardingTargetForSelector:selector];
}
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender {
    (void)sender;
    if (atomic_load(&quit_authorized)) return NSTerminateNow;
    atomic_store(&quit_requested,true);
    // Cancel this native attempt. The owner can display a non-blocking GPUI
    // confirmation, finalize outputs, then make a new authorized quit request.
    return NSTerminateCancel;
}
@end

// NSApplication's delegate is not retained. Keep both proxy and original alive
// through termination; other framework objects can retain their delegate target.
static MotiveTerminationDelegate *termination_delegate;

bool motive_lifecycle_install(void) {
    if (![NSThread isMainThread] || !NSApp) return false;
    if (termination_delegate) return NSApp.delegate==termination_delegate;
    id<NSApplicationDelegate> original=NSApp.delegate;
    if (!original) return false;
    MotiveTerminationDelegate *next=[MotiveTerminationDelegate new];
    next.originalDelegate=original;
    atomic_store(&quit_requested,false);atomic_store(&quit_authorized,false);
    NSApp.delegate=next;
    if (NSApp.delegate!=next) return false;
    termination_delegate=next;
    return true;
}
bool motive_lifecycle_take_quit_request(void) {
    return atomic_exchange(&quit_requested,false);
}
bool motive_lifecycle_allow_quit(void) {
    if (![NSThread isMainThread] || !NSApp || !termination_delegate) return false;
    // Fail closed if another subsystem replaced the delegate. Do not bypass an
    // unknown termination policy. A repeated authorization remains idempotent.
    if (atomic_load(&quit_authorized)) return NSApp.delegate==termination_delegate.originalDelegate;
    if (NSApp.delegate!=termination_delegate || !termination_delegate.originalDelegate) return false;
    // Restore the framework's original identity before its shutdown/cleanup.
    // Forwarded runtime callbacks have always executed with that original self.
    NSApp.delegate=termination_delegate.originalDelegate;
    if (NSApp.delegate!=termination_delegate.originalDelegate) return false;
    atomic_store(&quit_authorized,true);
    return true;
}

/* Stage Manager moves the windows of every other app aside when an app is
 * activated, and a window set aside stops producing captured content. Letting
 * the studio window join other apps' sets keeps the captured one on stage when
 * the owner comes back to Motive. It does not cover switching to a third app.
 * view is GPUI's live NSView, borrowed for this call. */
bool motive_lifecycle_share_stage(void *view) {
    if (![NSThread isMainThread] || !view) return false;
    NSWindow *window=((__bridge NSView *)view).window;
    if (!window) return false;
    if (@available(macOS 13.0, *)) {
        NSWindowCollectionBehavior behavior=window.collectionBehavior;
        behavior&=~(NSWindowCollectionBehaviorPrimary|NSWindowCollectionBehaviorAuxiliary);
        window.collectionBehavior=behavior|NSWindowCollectionBehaviorCanJoinAllApplications;
        return true;
    }
    return false;
}
/* SIGTERM and SIGINT ask for the same orderly close as Quit, without a dialog.
 * The first one only raises a flag for the owner's heartbeat. A second one, or an
 * owner that does not react in time, ends the process as the signal always did:
 * a frozen Motive must stay killable without SIGKILL. */
static const int64_t termination_patience = 15*NSEC_PER_SEC;
static const uint64_t termination_repeat = NSEC_PER_SEC;
static uint64_t termination_time; /* only on the signal queue */

static void termination_default(int sig, const char *reason) {
    static bool ending; /* the source also observes the signal sent below */
    if (ending) return;
    ending=true;
    fprintf(stderr,"{\"ok\":false,\"error\":{\"code\":\"%s\",\"message\":\"signal %d\"}}\n",reason,sig);
    signal(sig,SIG_DFL);
    kill(getpid(),sig);
}
static void termination_ignored_by_handler(int sig) {(void)sig;}
static void termination_received(int sig, dispatch_queue_t queue) {
    uint64_t now=clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    if (termination_time) {
        /* A terminal and its wrapper often deliver the same request twice. */
        if (now-termination_time>=termination_repeat) termination_default(sig,"TERMINATION_REPEATED");
        return;
    }
    termination_time=now;
    atomic_store(&termination_requested,true);
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,termination_patience),queue,^{
        if (atomic_load(&termination_requested)) termination_default(sig,"TERMINATION_UNATTENDED");
    });
}
void motive_lifecycle_handle_signals(void) {
    static dispatch_source_t sources[2];
    if (sources[0] || sources[1]) return;
    dispatch_queue_t queue=dispatch_queue_create("local.motive.signals",DISPATCH_QUEUE_SERIAL);
    const int signals[2]={SIGTERM,SIGINT};
    for (int i=0;i<2;i++) {
        int sig=signals[i];
        struct sigaction previous;
        /* Whoever launched us with the signal ignored (nohup, a shell's '&') meant it. */
        if (sigaction(sig,NULL,&previous)!=0 || previous.sa_handler==SIG_IGN) continue;
        sources[i]=dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL,(uintptr_t)sig,0,queue);
        if (!sources[i]) continue;
        dispatch_source_set_event_handler(sources[i],^{termination_received(sig,queue);});
        dispatch_resume(sources[i]);
        /* Ctrl-C reaches the whole process group. Ignored, not handled, because a
         * child inherits only that: the OBS muxer then lives to finish its file.
         * SIGTERM is for one process, so children keep its default action. */
        signal(sig,sig==SIGINT ? SIG_IGN:termination_ignored_by_handler);
    }
}
bool motive_lifecycle_take_termination(void) {
    return atomic_exchange(&termination_requested,false);
}
