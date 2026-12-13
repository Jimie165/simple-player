import { useEffect, useState } from 'react';
import { resolveMediaPath } from '@/utils/mediaPath';
import { usePlayerStore } from '@/store/usePlayerStore';
import type { SongMetadata } from '@/types';

export interface CoverArtwork {
    src: string | null;
    crossfade: boolean;
}

const emptyArtwork: CoverArtwork = { src: null, crossfade: false };

export function useCoverBackground(metadata: SongMetadata | null) {
    const [artwork, setArtwork] = useState<CoverArtwork>(emptyArtwork);
    const coverPath = metadata?.cover_path ?? null;

    useEffect(() => {
        let cancelled = false;
        // The cover may finish decoding after the audio overlap has ended.
        const { autoMixEnabled, mixing, autoMixTransitionSessionId, playbackSessionId } =
            usePlayerStore.getState();
        const crossfade =
            autoMixEnabled &&
            (mixing ||
                (autoMixTransitionSessionId !== null &&
                    autoMixTransitionSessionId === playbackSessionId));

        const loadBg = async () => {
            if (!coverPath) {
                setArtwork(emptyArtwork);
                return;
            }

            const resolved = await resolveMediaPath(coverPath);
            if (cancelled) return;
            if (!resolved) {
                setArtwork(emptyArtwork);
                return;
            }

            const image = new Image();
            image.src = resolved;
            await image.decode();
            if (!cancelled) {
                setArtwork((current) =>
                    current.src === resolved ? current : { src: resolved, crossfade },
                );
            }
        };

        void loadBg().catch((error: unknown) => {
            if (cancelled) return;
            console.error(error);
            setArtwork(emptyArtwork);
        });
        return () => {
            cancelled = true;
        };
    }, [coverPath]);

    return artwork;
}
