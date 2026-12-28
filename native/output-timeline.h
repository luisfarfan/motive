/* Where a recording's own clock sits on the system clock, taken from its video
 * packets: `origin` is the system time of its second zero, and it moves by the
 * paused time after each pause. Metadata only, written by OBS's packet thread
 * and read by the owner. Kept after the output stops, until the next start. */
#define MOTIVE_TIMELINE_SEGMENTS 256
typedef struct {int64_t start_usec,end_usec,origin_usec;} output_segment;
typedef struct {
    atomic_flag guard;
    unsigned count;
    bool overflow;
    output_segment segments[MOTIVE_TIMELINE_SEGMENTS];
} output_timeline;
static void output_timeline_reset(output_timeline *t) {
    t->count=0;t->overflow=false;atomic_flag_clear_explicit(&t->guard,memory_order_release);
}
/* Never waits: a reader can cost one packet, and the next one extends it. */
static void output_timeline_observe(output_timeline *t,int64_t sys_usec,int64_t file_usec) {
    if(atomic_flag_test_and_set_explicit(&t->guard,memory_order_acquire))return;
    int64_t origin=sys_usec-file_usec;
    output_segment *last=t->count?&t->segments[t->count-1]:NULL;
    if(last && llabs(last->origin_usec-origin)<2000)last->end_usec=sys_usec;
    else if(t->count<MOTIVE_TIMELINE_SEGMENTS)
        t->segments[t->count++]=(output_segment){.start_usec=sys_usec,.end_usec=sys_usec,.origin_usec=origin};
    else t->overflow=true;
    atomic_flag_clear_explicit(&t->guard,memory_order_release);
}
