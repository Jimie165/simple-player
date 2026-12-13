import { useState } from 'react';
import clsx from 'clsx';
import { motion } from 'framer-motion';
import CoverImage from '@/components/common/CoverImage';
import type { SongMetadata } from '@/types';
import type { CoverArtwork } from '@/features/player/now-playing/hooks/useCoverBackground';

export function NowPlayingCover({
    metadata,
    artwork,
    coverScale,
    isPlaying,
    compact,
}: {
    metadata: SongMetadata | null;
    artwork: CoverArtwork;
    coverScale: number;
    isPlaying: boolean;
    compact?: boolean;
}) {
    const [cover, setCover] = useState({ src: artwork.src, previous: null as string | null });
    if (cover.src !== artwork.src) {
        const base = cover.previous ?? cover.src;
        setCover({
            src: artwork.src,
            previous: artwork.crossfade && artwork.src && base !== artwork.src ? base : null,
        });
    }

    return (
        <motion.div
            layoutId="player-cover"
            className={compact ? "w-[clamp(3rem,14vw,4rem)] aspect-square flex-shrink-0" : "absolute inset-0"}
            transition={{ type: "spring", stiffness: 200, damping: 24, mass: 1 }}
        >
            <motion.div
                className={clsx(
                    "relative w-full h-full overflow-hidden bg-white/5",
                    compact ? "rounded-[8px]" : "rounded-[12px] md:rounded-[18px]"
                )}
                animate={{
                    scale: coverScale,
                    boxShadow: compact
                        ? (isPlaying ? "0 10px 20px -5px rgba(0, 0, 0, 0.4)" : "0 4px 10px -3px rgba(0, 0, 0, 0.2)")
                        : (isPlaying ? "0 20px 40px -8px rgba(0, 0, 0, 0.5)" : "0 10px 20px -5px rgba(0, 0, 0, 0.3)")
                }}
                transition={{ type: "spring", stiffness: 200, damping: 24, mass: 1 }}
            >
                {cover.src ? (
                    (cover.previous ? [cover.previous, cover.src] : [cover.src]).map((src) => {
                        const previous = src === cover.previous;
                        const fading = !previous && cover.previous !== null;
                        return (
                            <img
                                key={src}
                                src={src}
                                className={clsx(
                                    'absolute inset-0 w-full h-full object-cover',
                                    fading && 'smart-mix-cover-in',
                                )}
                                alt={previous ? '' : metadata?.title || "Cover"}
                                aria-hidden={previous || undefined}
                                onAnimationEnd={
                                    fading
                                        ? () =>
                                              setCover((current) =>
                                                  current === cover ? { ...current, previous: null } : current,
                                              )
                                        : undefined
                                }
                            />
                        );
                    })
                ) : (
                    <CoverImage
                        song={metadata}
                        className="w-full h-full object-cover"
                        iconClassName={compact ? "text-white/20 text-4xl" : "text-white/20 text-9xl"}
                    />
                )}
            </motion.div>
        </motion.div>
    );
}
