import { useRef, useEffect, useLayoutEffect, useState, useCallback, useImperativeHandle } from 'react';
import type { ReactNode, RefObject } from 'react';
import clsx from 'clsx';
import { motion } from 'framer-motion';
import { useNavigationStore } from '@/store/useNavigationStore';

interface ScrollAreaProps {
    children: ReactNode;
    className?: string;
    topOffset?: number;
    resetOnKeyChange?: unknown;
    navigationScrollKey?: number;
    navigationActive?: boolean;
    viewportRef?: RefObject<HTMLDivElement | null>;
}

export default function ScrollArea({ children, className, topOffset = 0, resetOnKeyChange, navigationScrollKey, navigationActive = true, viewportRef: externalViewportRef }: ScrollAreaProps) {
    const viewportRef = useRef<HTMLDivElement>(null);
    useImperativeHandle<HTMLDivElement | null, HTMLDivElement | null>(externalViewportRef, () => viewportRef.current, []);
    const thumbRef = useRef<HTMLDivElement>(null);
    const contentRef = useRef<HTMLDivElement>(null);

    // We use Refs for values that change frequently during drag to avoid stale closures in event listeners
    const thumbState = useRef({
        height: 0,
        top: 0,
        trackHeight: 0,
        scrollHeight: 0,
        scrollRatio: 0
    });

    const [isHovering, setIsHovering] = useState(false);
    const [isDragging, setIsDragging] = useState(false);
    const requestRef = useRef<number | undefined>(undefined);
    const resetStateRef = useRef<{ initialized: boolean; key: unknown }>({ initialized: false, key: undefined });

    const updateThumb = useCallback(() => {
        if (!viewportRef.current || !thumbRef.current) return;
        const { scrollTop, scrollHeight, clientHeight } = viewportRef.current;
        const trackHeight = clientHeight - topOffset;

        const viewportRatio = clientHeight / scrollHeight;

        if (viewportRatio >= 1) {
            thumbRef.current.style.display = 'none';
            thumbState.current.height = 0;
            return;
        }

        thumbRef.current.style.display = 'block';
        const height = Math.max(viewportRatio * trackHeight, 20);

        const maxScroll = scrollHeight - clientHeight;
        const maxThumb = trackHeight - height;

        // Clamp top position
        const top = maxScroll === 0 ? 0 : (scrollTop / maxScroll) * maxThumb;

        // Update DOM directly for performance
        thumbRef.current.style.height = `${height}px`;
        thumbRef.current.style.transform = `translateY(${top}px)`;

        // Update State Ref
        thumbState.current = {
            height,
            top,
            trackHeight,
            scrollHeight,
            scrollRatio: maxThumb > 0 ? maxScroll / maxThumb : 0
        };
    }, [topOffset]);

    // Throttled scroll handler using requestAnimationFrame
    const onScroll = useCallback(() => {
        if (requestRef.current) return;
        requestRef.current = requestAnimationFrame(() => {
            updateThumb();
            requestRef.current = undefined;
        });
    }, [updateThumb]);

    useEffect(() => {
        if (navigationScrollKey !== undefined) return;
        if (viewportRef.current) {
            // Activity resumes effects without remounting the retained scroll viewport.
            if (!resetStateRef.current.initialized || !Object.is(resetStateRef.current.key, resetOnKeyChange)) {
                viewportRef.current.scrollTop = 0;
                resetStateRef.current = { initialized: true, key: resetOnKeyChange };
            }
            updateThumb();
        }
    }, [resetOnKeyChange, updateThumb, navigationScrollKey]);

    useLayoutEffect(() => {
        const viewport = viewportRef.current;
        const content = contentRef.current;
        if (navigationScrollKey === undefined || !navigationActive || !viewport || !content) return;
        const top = useNavigationStore.getState().scrollPositions[navigationScrollKey] ?? 0;
        let position = top;
        let restoring = true;
        viewport.setAttribute('data-navigation-scroll-restoring', '');
        const observer = new ResizeObserver(restore);
        function restore() {
            if (!restoring || !viewport) return;
            viewport.scrollTop = top;
            updateThumb();
            if (Math.abs(viewport.scrollTop - top) < 1) stopRestoring();
        }
        function stopRestoring() {
            restoring = false;
            observer.disconnect();
            viewport?.removeAttribute('data-navigation-scroll-restoring');
        }
        const recordPosition = () => {
            if (!restoring && viewport.clientHeight > 0) position = viewport.scrollTop;
        };
        // Data and virtual-list measurements may arrive after the retained page is revealed.
        observer.observe(viewport);
        observer.observe(content);
        restore();
        viewport.addEventListener('wheel', stopRestoring, { passive: true });
        viewport.addEventListener('pointerdown', stopRestoring);
        viewport.addEventListener('keydown', stopRestoring);
        viewport.addEventListener('scroll', recordPosition, { passive: true });
        return () => {
            observer.disconnect();
            viewport.removeAttribute('data-navigation-scroll-restoring');
            viewport.removeEventListener('wheel', stopRestoring);
            viewport.removeEventListener('pointerdown', stopRestoring);
            viewport.removeEventListener('keydown', stopRestoring);
            viewport.removeEventListener('scroll', recordPosition);
            const navigation = useNavigationStore.getState();
            const visibleKey = navigation.activeOverlay?.scrollKey
                ?? navigation.activePlaylistDetail?.scrollKey ?? navigation.scrollKey;
            // Navigation already captured departing views before their layout could collapse.
            if (visibleKey === navigationScrollKey) {
                navigation.saveScrollPosition(navigationScrollKey, restoring ? top : position);
            }
        };
    }, [navigationScrollKey, navigationActive, updateThumb]);

    useEffect(() => {
        const viewport = viewportRef.current;
        const content = contentRef.current;
        if (!viewport || !content) return;

        const resizeObserver = new ResizeObserver(onScroll);

        // Observe both viewport (for resize) and content (for height change)
        resizeObserver.observe(viewport);
        resizeObserver.observe(content);

        // Also use MutationObserver as a backup for non-size-changing layout shifts that might affect scrollHeight (rare but possible)
        const mutationObserver = new MutationObserver(onScroll);
        mutationObserver.observe(content, { childList: true, subtree: true });

        viewport.addEventListener('scroll', onScroll);
        window.addEventListener('resize', onScroll);

        updateThumb();

        return () => {
            resizeObserver.disconnect();
            mutationObserver.disconnect();
            viewport.removeEventListener('scroll', onScroll);
            window.removeEventListener('resize', onScroll);
            if (requestRef.current) {
                cancelAnimationFrame(requestRef.current);
                requestRef.current = undefined;
            }
        };
    }, [onScroll, updateThumb]);

    // Drag Logic
    const dragInfo = useRef({
        startY: 0,
        startScrollTop: 0,
        scrollRatio: 0
    });
    const activePointerId = useRef<number | null>(null);

    const scheduleThumbUpdate = useCallback(() => {
        if (requestRef.current) return;
        requestRef.current = requestAnimationFrame(() => {
            updateThumb();
            requestRef.current = undefined;
        });
    }, [updateThumb]);

    const handleThumbPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
        e.preventDefault();
        e.stopPropagation();

        if (!viewportRef.current || !thumbRef.current) return;

        activePointerId.current = e.pointerId;
        try {
            thumbRef.current.setPointerCapture(e.pointerId);
        } catch {
            // Some browsers may reject capture if the pointer is already released.
        }

        dragInfo.current = {
            startY: e.clientY,
            startScrollTop: viewportRef.current.scrollTop,
            scrollRatio: thumbState.current.scrollRatio
        };

        setIsDragging(true);
    };

    useEffect(() => {
        if (!isDragging) return;
        const previousUserSelect = document.body.style.userSelect;
        document.body.style.userSelect = 'none';

        const handlePointerMove = (e: PointerEvent) => {
            if (!viewportRef.current) return;
            if (activePointerId.current !== null && e.pointerId !== activePointerId.current) return;

            const deltaY = e.clientY - dragInfo.current.startY;
            viewportRef.current.scrollTop = dragInfo.current.startScrollTop + (deltaY * dragInfo.current.scrollRatio);
            scheduleThumbUpdate();
        };

        const stopDragging = (e: PointerEvent) => {
            if (activePointerId.current !== null && e.pointerId !== activePointerId.current) return;

            activePointerId.current = null;
            setIsDragging(false);
            scheduleThumbUpdate();
        };

        window.addEventListener('pointermove', handlePointerMove);
        window.addEventListener('pointerup', stopDragging);
        window.addEventListener('pointercancel', stopDragging);

        return () => {
            document.body.style.userSelect = previousUserSelect;
            window.removeEventListener('pointermove', handlePointerMove);
            window.removeEventListener('pointerup', stopDragging);
            window.removeEventListener('pointercancel', stopDragging);
        };
    }, [isDragging, scheduleThumbUpdate]);

    const handleTrackClick = (e: React.MouseEvent) => {
        if (!viewportRef.current || e.target === thumbRef.current) return;

        const rect = e.currentTarget.getBoundingClientRect();
        const clickY = e.clientY - rect.top;
        const { scrollHeight, clientHeight } = viewportRef.current;
        const trackHeight = clientHeight - topOffset;

        const ratio = clickY / trackHeight;
        viewportRef.current.scrollTo({
            top: ratio * (scrollHeight - clientHeight),
            behavior: 'smooth'
        });
    };

    return (
        <div
            className={clsx("relative overflow-hidden flex-1 flex flex-col min-h-0", className)}
            onMouseEnter={() => setIsHovering(true)}
            onMouseLeave={() => setIsHovering(false)}
        >
            <motion.div
                ref={viewportRef}
                layoutScroll
                data-scroll-viewport
                data-navigation-scroll-key={navigationScrollKey}
                className="flex-1 w-full h-full overflow-y-auto overflow-x-hidden scrollbar-hidden"
            >
                <div ref={contentRef} className="relative isolate">
                    {children}
                </div>
            </motion.div>

            <div
                className={clsx(
                    "absolute bottom-0 w-2.5 z-50 transition-[opacity,right] duration-300 ease-[cubic-bezier(0.2,0,0,1)]",
                    (isHovering || isDragging) ? "opacity-100" : "opacity-0 pointer-events-none"
                )}
                style={{ top: topOffset, right: 'var(--queue-inset, 0px)' }}
                onClick={handleTrackClick}
            >
                <div
                    ref={thumbRef}
                    onPointerDown={handleThumbPointerDown}
                    className={clsx(
                        "absolute right-0.5 w-1.5 rounded-full transition-colors duration-150 cursor-default touch-none",
                        isDragging
                            ? "bg-outline-variant/80 dark:bg-outline-variant/80"
                            : "bg-outline-variant/40 hover:bg-outline-variant/60 dark:bg-outline-variant/40"
                    )}
                />
            </div>
        </div>
    );
}
