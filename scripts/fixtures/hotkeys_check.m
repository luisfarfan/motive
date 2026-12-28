/* Native check of native/hotkeys.m without a person at the keyboard.
 *   clang -fobjc-arc -framework AppKit -framework Carbon native/hotkeys.m \
 *       scripts/fixtures/hotkeys_check.m -o <private dir>/hotkeys-check
 *   hotkeys-check                    register, conflict, dispatch, release
 *   hotkeys-check probe CODE MODS    can this process claim it exclusively now?
 *   hotkeys-check hold CODE MODS S   claim it for S seconds
 * The dispatched event is synthetic and stays in this process: it proves the
 * handler and queue, not that a physical key press reaches them. */
#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
extern int32_t motive_hotkey_register(uint32_t,uint16_t,uint32_t);
extern void motive_hotkey_unregister_all(void);
extern int32_t motive_hotkey_take(void);
extern bool motive_hotkey_system_reserved(uint16_t,uint32_t);
extern char *motive_hotkey_label(uint16_t,uint32_t);
static int failures;
static void check(bool ok,const char *what) {printf("%s %s\n",ok ? "ok  ":"FAIL",what);if(!ok)failures++;}
static OSStatus press(UInt32 index) {
    EventRef event=NULL;EventHotKeyID key={'MOTV',index};
    CreateEvent(NULL,kEventClassKeyboard,kEventHotKeyPressed,GetCurrentEventTime(),kEventAttributeNone,&event);
    SetEventParameter(event,kEventParamDirectObject,typeEventHotKeyID,sizeof(key),&key);
    OSStatus status=SendEventToEventTarget(event,GetEventDispatcherTarget());ReleaseEvent(event);return status;
}
int main(int argc,char **argv) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        if(argc>=4) {
            int32_t status=motive_hotkey_register(0,(uint16_t)atoi(argv[2]),(uint32_t)atoi(argv[3]));
            printf("%d\n",status);fflush(stdout);
            if(!status && argc>=5)sleep((unsigned)atoi(argv[4]));
            motive_hotkey_unregister_all();return status ? 1:0;
        }
        const uint32_t all=15;
        check(motive_hotkey_register(0,kVK_F19,all)==noErr,"register");
        check(motive_hotkey_register(1,kVK_F19,all)==eventHotKeyExistsErr,"same combination is a conflict");
        check(motive_hotkey_register(0,kVK_F18,all)==paramErr,"index in use");
        check(motive_hotkey_register(3,kVK_F18,all)==noErr,"second combination");
        check(motive_hotkey_take()==-1,"nothing pressed");
        check(press(3)==noErr && press(0)==noErr,"synthetic events handled");
        check(motive_hotkey_take()==3 && motive_hotkey_take()==0 && motive_hotkey_take()==-1,"queue order");
        press(3);motive_hotkey_unregister_all();
        check(motive_hotkey_take()==-1,"release discards queued presses");
        check(press(0)==eventNotHandledErr,"no handler after release");
        check(motive_hotkey_register(0,kVK_F19,all)==noErr,"register again after release");
        motive_hotkey_unregister_all();
        char *label=motive_hotkey_label(kVK_ANSI_R,all);printf("     label %s\n",label);
        check(strlen(label)>12,"caption has every modifier and a key");free(label);
        printf("     system shift-command-3 reserved: %d\n",motive_hotkey_system_reserved(kVK_ANSI_3,3));
        return failures ? 1:0;
    }
}
