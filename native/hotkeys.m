#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#include <stdbool.h>
#include <stdint.h>

/* Global shortcuts through Carbon RegisterEventHotKey: the window server
 * delivers only the registered combinations, so neither Accessibility nor
 * Input Monitoring permission is needed and no other key is ever observed.
 * Capture for the settings screen uses a local monitor: it sees only events
 * already addressed to Motive. Everything here runs on the main thread. */
enum { MOTIVE_COMMAND=1,MOTIVE_SHIFT=2,MOTIVE_OPTION=4,MOTIVE_CONTROL=8 };
enum { HOTKEY_LIMIT=64,HOTKEY_QUEUE=32 };
static const OSType hotkey_signature='MOTV';
static EventHandlerRef hotkey_handler;
static EventHotKeyRef hotkey_refs[HOTKEY_LIMIT];
static uint32_t hotkey_queue[HOTKEY_QUEUE];
static unsigned hotkey_head,hotkey_count;
static id capture_monitor;
static bool capture_ready;
static uint16_t capture_code;
static uint32_t capture_modifiers;

static UInt32 carbon_modifiers(uint32_t m) {
    return (m&MOTIVE_COMMAND ? cmdKey:0)|(m&MOTIVE_SHIFT ? shiftKey:0)|
        (m&MOTIVE_OPTION ? optionKey:0)|(m&MOTIVE_CONTROL ? controlKey:0);
}
static OSStatus hotkey_pressed(EventHandlerCallRef next,EventRef event,void *data) {
    (void)next;(void)data;EventHotKeyID key;
    OSStatus status=GetEventParameter(event,kEventParamDirectObject,typeEventHotKeyID,NULL,sizeof(key),NULL,&key);
    if(status!=noErr || key.signature!=hotkey_signature)return eventNotHandledErr;
    /* A full queue drops the newest press; it never blocks or overwrites. */
    if(hotkey_count<HOTKEY_QUEUE)hotkey_queue[(hotkey_head+hotkey_count++)%HOTKEY_QUEUE]=key.id;
    return noErr;
}
/* `index` is the caller's binding index. Exclusive registration is what makes
 * a combination already taken by another app an error instead of a surprise. */
int32_t motive_hotkey_register(uint32_t index,uint16_t code,uint32_t modifiers) {
    if(![NSThread isMainThread] || index>=HOTKEY_LIMIT || hotkey_refs[index])return paramErr;
    if(!hotkey_handler) {
        EventTypeSpec type={kEventClassKeyboard,kEventHotKeyPressed};
        OSStatus status=InstallEventHandler(GetEventDispatcherTarget(),hotkey_pressed,1,&type,NULL,&hotkey_handler);
        if(status!=noErr)return status;
    }
    EventHotKeyID key={hotkey_signature,index};
    return RegisterEventHotKey(code,carbon_modifiers(modifiers),key,GetEventDispatcherTarget(),
        kEventHotKeyExclusive,&hotkey_refs[index]);
}
void motive_hotkey_unregister_all(void) {
    for(unsigned i=0;i<HOTKEY_LIMIT;i++) if(hotkey_refs[i]) {UnregisterEventHotKey(hotkey_refs[i]);hotkey_refs[i]=NULL;}
    if(hotkey_handler) {RemoveEventHandler(hotkey_handler);hotkey_handler=NULL;}
    hotkey_head=hotkey_count=0;
}
int32_t motive_hotkey_take(void) {
    if(!hotkey_count)return -1;
    uint32_t index=hotkey_queue[hotkey_head];
    hotkey_head=(hotkey_head+1)%HOTKEY_QUEUE;hotkey_count--;return (int32_t)index;
}
/* Enabled combinations of Keyboard settings (screenshots, Spotlight, Spaces). */
bool motive_hotkey_system_reserved(uint16_t code,uint32_t modifiers) {
    CFArrayRef list=NULL;
    if(CopySymbolicHotKeys(&list)!=noErr || !list)return false;
    UInt32 wanted=carbon_modifiers(modifiers),mask=cmdKey|shiftKey|optionKey|controlKey;bool found=false;
    for(NSDictionary *key in (__bridge NSArray *)list) {
        if([key[(__bridge NSString *)kHISymbolicHotKeyEnabled] boolValue] &&
           [key[(__bridge NSString *)kHISymbolicHotKeyCode] unsignedIntValue]==code &&
           ([key[(__bridge NSString *)kHISymbolicHotKeyModifiers] unsignedIntValue]&mask)==wanted) {found=true;break;}
    }
    CFRelease(list);return found;
}
void motive_hotkey_capture_end(void) {
    if(capture_monitor)[NSEvent removeMonitor:capture_monitor];
    capture_monitor=nil;capture_ready=false;
}
void motive_hotkey_capture_begin(void) {
    motive_hotkey_capture_end();
    capture_monitor=[NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event) {
        if(!capture_ready && !event.isARepeat) {
            NSEventModifierFlags f=event.modifierFlags;
            capture_code=event.keyCode;
            capture_modifiers=(f&NSEventModifierFlagCommand ? MOTIVE_COMMAND:0)|(f&NSEventModifierFlagShift ? MOTIVE_SHIFT:0)|
                (f&NSEventModifierFlagOption ? MOTIVE_OPTION:0)|(f&NSEventModifierFlagControl ? MOTIVE_CONTROL:0);
            capture_ready=true;
        }
        return nil;
    }];
}
bool motive_hotkey_capture_take(uint16_t *code,uint32_t *modifiers) {
    if(!capture_ready)return false;
    capture_ready=false;*code=capture_code;*modifiers=capture_modifiers;return true;
}
static NSString *special_key(uint16_t code) {
    static NSDictionary *names;static dispatch_once_t once;
    dispatch_once(&once,^{names=@{@(kVK_Return):@"↩",@(kVK_Tab):@"⇥",@(kVK_Space):@"Espacio",@(kVK_Delete):@"⌫",
        @(kVK_ForwardDelete):@"⌦",@(kVK_Home):@"↖",@(kVK_End):@"↘",@(kVK_PageUp):@"⇞",@(kVK_PageDown):@"⇟",
        @(kVK_LeftArrow):@"←",@(kVK_RightArrow):@"→",@(kVK_UpArrow):@"↑",@(kVK_DownArrow):@"↓",
        @(kVK_F1):@"F1",@(kVK_F2):@"F2",@(kVK_F3):@"F3",@(kVK_F4):@"F4",@(kVK_F5):@"F5",@(kVK_F6):@"F6",
        @(kVK_F7):@"F7",@(kVK_F8):@"F8",@(kVK_F9):@"F9",@(kVK_F10):@"F10",@(kVK_F11):@"F11",@(kVK_F12):@"F12",
        @(kVK_F13):@"F13",@(kVK_F14):@"F14",@(kVK_F15):@"F15",@(kVK_F16):@"F16",@(kVK_F17):@"F17",@(kVK_F18):@"F18",
        @(kVK_F19):@"F19",@(kVK_F20):@"F20"};});
    return names[@(code)];
}
/* Bindings are physical keys; the caption follows the current layout. */
char *motive_hotkey_label(uint16_t code,uint32_t modifiers) {
    NSMutableString *text=[NSMutableString string];
    if(modifiers&MOTIVE_CONTROL)[text appendString:@"⌃"];
    if(modifiers&MOTIVE_OPTION)[text appendString:@"⌥"];
    if(modifiers&MOTIVE_SHIFT)[text appendString:@"⇧"];
    if(modifiers&MOTIVE_COMMAND)[text appendString:@"⌘"];
    NSString *name=special_key(code);
    if(!name && [NSThread isMainThread]) {
        TISInputSourceRef source=TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
        CFDataRef data=source ? TISGetInputSourceProperty(source,kTISPropertyUnicodeKeyLayoutData):NULL;
        if(data) {
            UniChar characters[4];UniCharCount length=0;UInt32 dead=0;
            if(UCKeyTranslate((const UCKeyboardLayout *)CFDataGetBytePtr(data),code,kUCKeyActionDisplay,0,LMGetKbdType(),
                kUCKeyTranslateNoDeadKeysMask,&dead,4,&length,characters)==noErr && length)
                name=[[NSString stringWithCharacters:characters length:length] uppercaseString];
        }
        if(source)CFRelease(source);
    }
    [text appendString:name.length ? name:[NSString stringWithFormat:@"Tecla %u",code]];
    return strdup(text.UTF8String);
}
