export type AutoMixMode = 'conservative' | 'standard' | 'aggressive';

export interface Beat {
    time: number;
    probability: number;
}

export interface TrackAnalysis {
    version: number;
    start: number;
    end: number;
    valid_start: number;
    valid_end: number;
    beats: Beat[];
    downbeats: Beat[];
    anchors: { time: number; novelty: number }[];
    rms: number[];
    /** Per 100 ms: how strongly the onsets repeat one beat later (0-1), over 8 s around it. */
    pulse: number[];
    vocal_ratio: number[];
}

export interface MixPlan {
    a_start: number;
    b_entry: number;
    duration: number;
    handover: number;
    /** When the player reports B as the current song, as Apple Music's now-playing switches. */
    announce: number;
    clock_a: [number, number][];
    clock_b: [number, number][];
    incoming_gain: number;
    grid_error_ms: number;
    /** Allow B's kick and highs before handover. */
    lead_beat: boolean;
    /** Allow B's mids when its intro has no vocals. */
    lead_body: boolean;
    /** Output seconds, A low/mid/high, B low/mid/high; empty for the silence-trim blend. */
    band_knots: [number, number, number, number, number, number, number][];
    /** Output seconds, A low-pass Hz, B high-pass Hz, moving in octaves; empty for no sweep. */
    filter_knots: [number, number, number][];
}
