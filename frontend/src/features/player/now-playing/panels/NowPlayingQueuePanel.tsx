import clsx from 'clsx';
import { sidePanelBottomInset } from '@/features/player/now-playing/shared/panelMask';
import { motion } from 'framer-motion';
import type { Variants } from 'framer-motion';
import NowPlayingQueue from '@/features/player/NowPlayingQueue';

interface NowPlayingQueuePanelProps {
    variant?: 'side' | 'narrow';
    isQueueOpen: boolean;
    queueMounted: boolean;
    panelFlipTarget: 'queue' | 'lyrics' | null;
    isPanelFlipping: boolean;
    onClose: () => void;
    queueScrollToTopSignal: number;
    onUserScrollDirection?: (direction: 'up' | 'down', delta?: number) => void;
    narrowControlsVisible?: boolean;
}

export default function NowPlayingQueuePanel({
    variant = 'side',
    isQueueOpen,
    queueMounted,
    panelFlipTarget,
    isPanelFlipping,
    onClose,
    queueScrollToTopSignal,
    onUserScrollDirection,
    narrowControlsVisible = true,
}: NowPlayingQueuePanelProps) {
    const isFlippingIn = panelFlipTarget === 'queue' && isPanelFlipping && isQueueOpen;
    const isFlippingOut = panelFlipTarget === 'lyrics' && isPanelFlipping;
    const isVisible = isQueueOpen && !isFlippingOut;

    // 动画配置
    const variants: Variants = {
        visible: {
            opacity: 1,
            scale: 1,
            y: 0,
            transition: {
                y: { type: 'spring', stiffness: 90, damping: 14, mass: 0.8 },
                scale: { type: 'spring', stiffness: 90, damping: 14, mass: 0.8 },
                opacity: { duration: 0.35, ease: 'easeOut' },
                delay: (panelFlipTarget === null && isQueueOpen) ? 0.22 : (isFlippingIn ? 0.08 : 0)
            }
        },
        hidden: {
            opacity: 0,
            scale: isPanelFlipping ? 0.96 : 0.94,
            y: isPanelFlipping ? 16 : 40,
            transition: {
                duration: isFlippingOut ? 0.25 : 0.35,
                ease: 'easeOut'
            }
        }
    };

    return (
        <div
            style={variant === 'side' ? { bottom: sidePanelBottomInset } : undefined}
            className={clsx(
                variant === 'side'
                    ? 'absolute top-0 right-0 w-[54%] flex flex-col z-10 overflow-hidden justify-center pl-[clamp(1rem,2.5vw,2.5rem)] pr-[clamp(1.5rem,5vw,4.5rem)]'
                    : 'absolute inset-0 w-full h-full flex flex-col z-10 overflow-hidden',
                isQueueOpen ? 'pointer-events-auto' : 'pointer-events-none'
            )}
        >
            <div className="relative flex-1 overflow-hidden">
                <motion.div
                    className={clsx(
                        'absolute inset-0 origin-center transform-gpu',
                        !isVisible && 'pointer-events-none'
                    )}
                    initial="hidden"
                    animate={isVisible ? "visible" : "hidden"}
                    variants={variants}
                >
                    {queueMounted && (
                        <NowPlayingQueue
                            onNavigate={onClose}
                            scrollToTopSignal={queueScrollToTopSignal}
                            isOpen={isQueueOpen}
                            onUserScrollDirection={onUserScrollDirection}
                            variant={variant}
                            narrowControlsVisible={narrowControlsVisible}
                        />
                    )}
                </motion.div>
            </div>
        </div>
    );
}
