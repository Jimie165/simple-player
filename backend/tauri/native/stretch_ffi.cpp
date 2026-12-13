#include "signalsmith/signalsmith-stretch.h"

using Stretch = signalsmith::stretch::SignalsmithStretch<float>;

extern "C" {

Stretch* sp_stretch_new(int channels, float sample_rate) {
    auto* s = new Stretch();
    s->presetDefault(channels, sample_rate);
    return s;
}

void sp_stretch_destroy(Stretch* s) {
    delete s;
}

int sp_stretch_input_latency(const Stretch* s) {
    return s->inputLatency();
}

int sp_stretch_output_latency(const Stretch* s) {
    return s->outputLatency();
}

void sp_stretch_process(
    Stretch* s,
    const float* left_in,
    const float* right_in,
    int in_frames,
    float* left_out,
    float* right_out,
    int out_frames
) {
    const float* inputs[2] = { left_in, right_in };
    float* outputs[2] = { left_out, right_out };
    s->process(inputs, in_frames, outputs, out_frames);
}

void sp_stretch_flush(
    Stretch* s,
    float* left_out,
    float* right_out,
    int out_frames,
    float playback_rate
) {
    float* outputs[2] = { left_out, right_out };
    s->flush(outputs, out_frames, playback_rate);
}

} // extern "C"
