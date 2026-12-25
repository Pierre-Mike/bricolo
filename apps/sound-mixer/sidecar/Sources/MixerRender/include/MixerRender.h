#ifndef MIXER_RENDER_H
#define MIXER_RENDER_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// One tapped app's sound on its way to the speakers. The control thread sets
// the gain; the audio thread calls sm_render_process, which never allocates,
// locks or logs.
typedef struct sm_render sm_render;

// A buffer of interleaved 32-bit float samples, laid out as Core Audio's
// AudioBuffer.
typedef struct {
    uint32_t channels;
    uint32_t bytes;
    void *data;
} sm_buffer;

// `ramp_frames` is how long a change of gain takes. `first_input` skips the
// input buffers before the tap's, which are the output device's own inputs.
// `left` and `right` are the output channels, from 0, that play stereo.
// While `audible` is false the render only listens: it plays silence, and the
// gain stays where it is.
// Returns NULL when out of memory.
sm_render *sm_render_create(float gain, uint32_t ramp_frames, uint32_t first_input,
                            uint32_t left, uint32_t right, bool audible);
void sm_render_destroy(sm_render *render);

// Any thread.
void sm_render_set_gain(sm_render *render, float gain);
void sm_render_set_audible(sm_render *render, bool audible);
// Whether a sample other than zero has arrived since the last call.
bool sm_render_take_heard(sm_render *render);
// How many times the audio thread has called.
uint64_t sm_render_cycles(const sm_render *render);

// The audio thread.
void sm_render_process(sm_render *render, const sm_buffer *in, uint32_t in_count,
                       const sm_buffer *out, uint32_t out_count);

#ifdef __APPLE__
#include <CoreAudio/CoreAudio.h>

// Makes `render` the device's IOProc. The device must stop and the IOProc go
// before `render` is destroyed.
OSStatus sm_render_attach(sm_render *_Nonnull render, AudioObjectID device,
                          AudioDeviceIOProcID _Nullable *_Nonnull proc);
// Tells the device that the IOProc does not read its first `skip` input
// streams of `total`, so that a headset's microphone stays closed.
OSStatus sm_render_skip_inputs(AudioObjectID device, AudioDeviceIOProcID _Nonnull proc,
                               uint32_t skip, uint32_t total);
#endif

#endif
