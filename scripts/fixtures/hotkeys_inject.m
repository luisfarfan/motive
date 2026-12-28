/* Test only. Sends, inside a Motive instance started by the tester, the Carbon
 * event the window server would send for a registered shortcut.
 *   clang -fobjc-arc -dynamiclib -framework AppKit -framework Carbon \
 *       scripts/fixtures/hotkeys_inject.m -o <private dir>/inject.dylib
 *   PRESS_FILE=<private dir>/press DYLD_INSERT_LIBRARIES=<private dir>/inject.dylib \
 *       target/Motive.app/Contents/MacOS/motive
 * Launch the executable directly: system launchers such as nohup drop DYLD_*.
 * Writing a binding index to PRESS_FILE (create elsewhere, then rename) presses
 * it once. It does not prove that a physical key reaches the registration. */
#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
__attribute__((constructor)) static void go(void){
  const char *path=getenv("PRESS_FILE");if(!path)return;NSString *file=@(path);
  static dispatch_source_t t;t=dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER,0,0,dispatch_get_main_queue());
  dispatch_source_set_timer(t,DISPATCH_TIME_NOW,50*NSEC_PER_MSEC,0);
  dispatch_source_set_event_handler(t,^{
    NSString *s=[NSString stringWithContentsOfFile:file encoding:NSUTF8StringEncoding error:nil];if(!s.length)return;
    unlink(path);EventRef e=NULL;EventHotKeyID k={'MOTV',(UInt32)s.intValue};
    CreateEvent(NULL,kEventClassKeyboard,kEventHotKeyPressed,GetCurrentEventTime(),kEventAttributeNone,&e);
    SetEventParameter(e,kEventParamDirectObject,typeEventHotKeyID,sizeof(k),&k);
    fprintf(stderr,"INJECT %d -> %d\n",s.intValue,(int)SendEventToEventTarget(e,GetEventDispatcherTarget()));ReleaseEvent(e);});
  dispatch_resume(t);}
