// Reads, or changes, whether ONE app is hidden: the one with this pid AND this
// executable. Anything else is refused, so a wrong pid can never reach another
// app. Hiding uses NSRunningApplication, which needs no permission.
//
// The H24 measurement uses it to put the instance it started itself into the
// state in which macOS may throttle an app nobody can see.
//
//   h24_app_state state|hide|unhide <pid> <executable>
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>

int main(int argc, const char **argv) {
    @autoreleasepool {
        if (argc != 4) {
            fprintf(stderr, "usage: h24_app_state state|hide|unhide <pid> <executable>\n");
            return 2;
        }
        NSString *verb = @(argv[1]);
        pid_t pid = (pid_t)atoi(argv[2]);
        NSString *expected = [@(argv[3]) stringByResolvingSymlinksInPath];
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (!app) {
            puts("{\"error\":\"NOT_RUNNING\"}");
            return 1;
        }
        if (![app.executableURL.path.stringByResolvingSymlinksInPath isEqualToString:expected]) {
            puts("{\"error\":\"NOT_THE_EXPECTED_APP\"}");
            return 1;
        }
        BOOL hide = [verb isEqualToString:@"hide"], unhide = [verb isEqualToString:@"unhide"];
        if (!hide && !unhide && ![verb isEqualToString:@"state"]) return 2;
        // From a command-line tool the request reports NO and is carried out
        // all the same, so what counts is the state read afterwards. That
        // property only changes when the run loop turns.
        BOOL sent = hide ? [app hide] : unhide ? [app unhide] : NO;
        for (int turn = 0; (hide || unhide) && app.hidden != hide && turn < 30; turn++)
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.1]];

        NSArray *list = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionAll | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
        int windows = 0, onscreen = 0;
        for (NSDictionary *window in list) {
            if ([window[(id)kCGWindowOwnerPID] intValue] != pid || [window[(id)kCGWindowLayer] intValue] != 0) continue;
            windows++;
            if ([window[(id)kCGWindowIsOnscreen] boolValue]) onscreen++;
        }
        NSDictionary *session = CFBridgingRelease(CGSessionCopyCurrentDictionary());
        NSDictionary *state = @{
            @"pid": @(pid), @"request_sent": @(sent), @"hidden": @(app.hidden), @"active": @(app.active),
            @"windows": @(windows), @"windows_onscreen": @(onscreen),
            @"screen_locked": @([session[@"CGSSessionScreenIsLocked"] boolValue]),
        };
        NSData *json = [NSJSONSerialization dataWithJSONObject:state options:NSJSONWritingSortedKeys error:nil];
        puts([[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
    }
    return 0;
}
