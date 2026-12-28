/* H23 live captions: a copy of one mixer input for on-device recognition.
 *
 * Runs inside the existing capture callback, which libobs calls after the
 * input's filters and before its fader. It only copies: the samples, their
 * timing and the mix never change, and it never waits. Without a listener it
 * costs one atomic load. A muted input is copied as silence, so nothing the
 * audience cannot hear is ever recognised.
 *
 * One consumer thread (Rust) reads. At most one input matches at a time; the
 * producer flag only covers the instant in which the chosen input changes. */
#define CAPTION_FRAMES (1u<<18) /* 5.4 s at 48 kHz */
#define CAPTION_BLOCKS 1024u
static struct {
    atomic_flag producer;
    atomic_uint_fast64_t wanted; /* hash of the input id; 0 = nobody listens */
    atomic_uint_fast64_t frames_written,frames_read,blocks_written,blocks_read,dropped;
    struct {uint64_t timestamp;uint32_t frames;} blocks[CAPTION_BLOCKS];
    float samples[CAPTION_FRAMES];
} caption_tap={.producer=ATOMIC_FLAG_INIT};

static uint64_t caption_hash(const char *id) {
    uint64_t hash=14695981039346656037ull;
    for(;*id;id++)hash=(hash^(unsigned char)*id)*1099511628211ull;
    return hash?hash:1;
}
static void caption_tap_push(const char *id,obs_source_t *source,const struct audio_data *data,bool muted) {
    uint64_t wanted=atomic_load_explicit(&caption_tap.wanted,memory_order_relaxed);
    if(!wanted || wanted!=caption_hash(id) || !data->data[0])return;
    if(atomic_flag_test_and_set_explicit(&caption_tap.producer,memory_order_acquire))return;
    uint64_t at=atomic_load_explicit(&caption_tap.frames_written,memory_order_relaxed);
    uint64_t block=atomic_load_explicit(&caption_tap.blocks_written,memory_order_relaxed);
    bool room=at+data->frames-atomic_load_explicit(&caption_tap.frames_read,memory_order_acquire)<=CAPTION_FRAMES &&
        block-atomic_load_explicit(&caption_tap.blocks_read,memory_order_acquire)<CAPTION_BLOCKS;
    if(room) {
        const float *left=(const float *)data->data[0],*right=(const float *)data->data[1];
        for(uint32_t i=0;i<data->frames;i++) {
            float v=muted?0:right?(left[i]+right[i])*.5f:left[i];
            caption_tap.samples[(at+i)%CAPTION_FRAMES]=isfinite(v)?v:0;
        }
        /* The callback carries the capture time; the recording also applies
         * the input's sync offset, so captions must too. */
        int64_t offset=obs_source_get_sync_offset(source);
        caption_tap.blocks[block%CAPTION_BLOCKS].timestamp=data->timestamp+(uint64_t)offset;
        caption_tap.blocks[block%CAPTION_BLOCKS].frames=data->frames;
        atomic_store_explicit(&caption_tap.frames_written,at+data->frames,memory_order_release);
        atomic_store_explicit(&caption_tap.blocks_written,block+1,memory_order_release);
    } else atomic_fetch_add_explicit(&caption_tap.dropped,1,memory_order_relaxed);
    atomic_flag_clear_explicit(&caption_tap.producer,memory_order_release);
}
/* Empty id stops the copy. Owner thread. While somebody listens, macOS must not
 * put a hidden application to sleep: the last phrase and the files of a
 * recording are finished after its output, and its own activity, have ended. */
void motive_caption_select(const char *input) {
    static id<NSObject> activity;
    bool listening=input && *input;
    atomic_store(&caption_tap.wanted,listening?caption_hash(input):0);
    if(listening && !activity)
        activity=[[NSProcessInfo processInfo] beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep reason:@"Subtítulos en vivo"];
    else if(!listening && activity) {[[NSProcessInfo processInfo] endActivity:activity];activity=nil;}
}
/* One block, or 0 when there is none. Consumer thread only. */
uint32_t motive_caption_read(float *out,uint32_t capacity,uint64_t *timestamp) {
    uint64_t block=atomic_load_explicit(&caption_tap.blocks_read,memory_order_relaxed);
    if(!out || !timestamp || block==atomic_load_explicit(&caption_tap.blocks_written,memory_order_acquire))return 0;
    uint32_t frames=caption_tap.blocks[block%CAPTION_BLOCKS].frames,copied=frames<capacity?frames:capacity;
    uint64_t at=atomic_load_explicit(&caption_tap.frames_read,memory_order_relaxed);
    for(uint32_t i=0;i<copied;i++)out[i]=caption_tap.samples[(at+i)%CAPTION_FRAMES];
    *timestamp=caption_tap.blocks[block%CAPTION_BLOCKS].timestamp;
    atomic_store_explicit(&caption_tap.frames_read,at+frames,memory_order_release);
    atomic_store_explicit(&caption_tap.blocks_read,block+1,memory_order_release);
    return copied;
}
uint64_t motive_caption_dropped(void) {return atomic_load(&caption_tap.dropped);}

/* Verification only: a process started with MOTIVE_TEST_SPEECH_FILE plays that
 * file, in a loop, through the `pulse` fixture instead of its 1 kHz bursts. It
 * lets synthesised speech cross the real mixer without a microphone and without
 * sounding on a speaker. No command can set or change it. */
static float *speech_fixture_load(uint64_t *frames) {
    *frames=0;
    const char *path=getenv("MOTIVE_TEST_SPEECH_FILE");
    if(!path || path[0]!='/')return NULL;
    @autoreleasepool {
        AVAudioFile *file=[[AVAudioFile alloc] initForReading:[NSURL fileURLWithPath:@(path)] error:NULL];
        if(!file || file.processingFormat.sampleRate!=48000 || file.length<48000 || file.length>48000*600)return NULL;
        AVAudioPCMBuffer *buffer=[[AVAudioPCMBuffer alloc] initWithPCMFormat:file.processingFormat frameCapacity:(AVAudioFrameCount)file.length];
        if(![file readIntoBuffer:buffer error:NULL] || !buffer.floatChannelData || buffer.frameLength<48000)return NULL;
        float *samples=malloc(buffer.frameLength*sizeof(float));
        if(samples) {
            memcpy(samples,buffer.floatChannelData[0],buffer.frameLength*sizeof(float));*frames=buffer.frameLength;
        }
        return samples;
    }
}
