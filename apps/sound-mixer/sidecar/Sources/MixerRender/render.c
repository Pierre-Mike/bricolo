#include "MixerRender.h"

#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

struct sm_render {
    // Shared between the two threads.
    _Atomic float gain;
    _Atomic bool heard;
    _Atomic bool audible;
    _Atomic uint64_t cycles;
    // The audio thread's own.
    float current;
    float target;
    float step;
    uint32_t left_to_ramp;
    // Set once.
    uint32_t ramp_frames;
    uint32_t first_input;
    uint32_t left;
    uint32_t right;
};

sm_render *sm_render_create(float gain, uint32_t ramp_frames, uint32_t first_input,
                            uint32_t left, uint32_t right, bool audible) {
    sm_render *r = calloc(1, sizeof *r);
    if (!r) return NULL;
    atomic_init(&r->gain, gain);
    atomic_init(&r->heard, false);
    atomic_init(&r->audible, audible);
    atomic_init(&r->cycles, 0);
    r->current = r->target = gain;
    r->ramp_frames = ramp_frames ? ramp_frames : 1;
    r->first_input = first_input;
    r->left = left;
    r->right = right;
    return r;
}

void sm_render_destroy(sm_render *render) { free(render); }

void sm_render_set_gain(sm_render *render, float gain) {
    atomic_store_explicit(&render->gain, gain, memory_order_relaxed);
}

void sm_render_set_audible(sm_render *render, bool audible) {
    atomic_store_explicit(&render->audible, audible, memory_order_relaxed);
}

bool sm_render_take_heard(sm_render *render) {
    return atomic_exchange_explicit(&render->heard, false, memory_order_relaxed);
}

uint64_t sm_render_cycles(const sm_render *render) {
    return atomic_load_explicit(&render->cycles, memory_order_relaxed);
}

// One channel inside the interleaved buffers.
typedef struct {
    float *samples;
    uint32_t stride;
    uint32_t frames;
} channel;

// Channel `index` counted across the buffers; `samples` is NULL without one.
static channel find(const sm_buffer *buffers, uint32_t count, uint32_t index) {
    for (uint32_t i = 0; i < count; i++) {
        uint32_t channels = buffers[i].channels;
        if (index < channels) {
            if (!buffers[i].data) break;
            return (channel){(float *)buffers[i].data + index, channels,
                             buffers[i].bytes / (uint32_t)sizeof(float) / channels};
        }
        index -= channels;
    }
    return (channel){NULL, 0, 0};
}

void sm_render_process(sm_render *r, const sm_buffer *in, uint32_t in_count,
                       const sm_buffer *out, uint32_t out_count) {
    atomic_fetch_add_explicit(&r->cycles, 1, memory_order_relaxed);
    uint32_t out_channels = 0;
    for (uint32_t i = 0; i < out_count; i++) {
        out_channels += out[i].channels;
        if (out[i].data) memset(out[i].data, 0, out[i].bytes);
    }

    uint32_t skip = r->first_input < in_count ? r->first_input : in_count;
    channel in_l = find(in + skip, in_count - skip, 0);
    channel in_r = find(in + skip, in_count - skip, 1);
    if (!in_l.samples) return;
    if (!in_r.samples) in_r = in_l;
    uint32_t frames = in_l.frames < in_r.frames ? in_l.frames : in_r.frames;

    if (!atomic_load_explicit(&r->heard, memory_order_relaxed)) {
        for (uint32_t i = 0; i < frames; i++) {
            if (in_l.samples[i * in_l.stride] != 0 || in_r.samples[i * in_r.stride] != 0) {
                atomic_store_explicit(&r->heard, true, memory_order_relaxed);
                break;
            }
        }
    }
    if (!atomic_load_explicit(&r->audible, memory_order_relaxed)) return;

    bool stereo = out_channels > 1;
    bool fits = r->left < out_channels && r->right < out_channels;
    channel out_l = find(out, out_count, stereo && fits ? r->left : 0);
    channel out_r = stereo ? find(out, out_count, fits ? r->right : 1) : out_l;
    if (!out_l.samples || !out_r.samples) return;
    if (out_l.frames < frames) frames = out_l.frames;
    if (out_r.frames < frames) frames = out_r.frames;

    float wanted = atomic_load_explicit(&r->gain, memory_order_relaxed);
    if (wanted != r->target) {
        r->target = wanted;
        r->left_to_ramp = r->ramp_frames;
        r->step = (wanted - r->current) / (float)r->ramp_frames;
    }
    for (uint32_t i = 0; i < frames; i++) {
        if (r->left_to_ramp > 0) {
            r->current += r->step;
            if (--r->left_to_ramp == 0) r->current = r->target;
        }
        float l = in_l.samples[i * in_l.stride] * r->current;
        float right = in_r.samples[i * in_r.stride] * r->current;
        if (stereo) {
            out_l.samples[i * out_l.stride] = l;
            out_r.samples[i * out_r.stride] = right;
        } else {
            out_l.samples[i * out_l.stride] = (l + right) * 0.5f;
        }
    }
}

#ifdef __APPLE__
_Static_assert(sizeof(sm_buffer) == sizeof(AudioBuffer), "sm_buffer is an AudioBuffer");
_Static_assert(offsetof(sm_buffer, channels) == offsetof(AudioBuffer, mNumberChannels), "channels");
_Static_assert(offsetof(sm_buffer, bytes) == offsetof(AudioBuffer, mDataByteSize), "bytes");
_Static_assert(offsetof(sm_buffer, data) == offsetof(AudioBuffer, mData), "data");

static OSStatus io_proc(AudioObjectID device, const AudioTimeStamp *now,
                        const AudioBufferList *in, const AudioTimeStamp *in_time,
                        AudioBufferList *out, const AudioTimeStamp *out_time, void *client) {
    (void)device, (void)now, (void)in_time, (void)out_time;
    sm_render_process(client, in ? (const sm_buffer *)in->mBuffers : NULL, in ? in->mNumberBuffers : 0,
                      out ? (const sm_buffer *)out->mBuffers : NULL, out ? out->mNumberBuffers : 0);
    return noErr;
}

OSStatus sm_render_attach(sm_render *render, AudioObjectID device, AudioDeviceIOProcID *proc) {
    return AudioDeviceCreateIOProcID(device, io_proc, render, proc);
}

OSStatus sm_render_skip_inputs(AudioObjectID device, AudioDeviceIOProcID proc, uint32_t skip, uint32_t total) {
    size_t size = offsetof(AudioHardwareIOProcStreamUsage, mStreamIsOn) + total * sizeof(UInt32);
    if (size < sizeof(AudioHardwareIOProcStreamUsage)) size = sizeof(AudioHardwareIOProcStreamUsage);
    AudioHardwareIOProcStreamUsage *usage = calloc(1, size);
    if (!usage) return kAudioHardwareUnspecifiedError;
    usage->mIOProc = (void *)proc;
    usage->mNumberStreams = total;
    for (uint32_t i = skip; i < total; i++) usage->mStreamIsOn[i] = 1;
    AudioObjectPropertyAddress address = {kAudioDevicePropertyIOProcStreamUsage, kAudioObjectPropertyScopeInput,
                                          kAudioObjectPropertyElementMain};
    OSStatus status = AudioObjectSetPropertyData(device, &address, 0, NULL, (UInt32)size, usage);
    free(usage);
    return status;
}
#endif
