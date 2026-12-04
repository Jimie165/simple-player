import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import '@/components/common/HorizontalShelf.css';

interface HorizontalShelfProps {
    label: string;
    children: ReactNode;
    className?: string;
    alignToCover?: boolean;
}

const ARROW_EDGE = 6;

export default function HorizontalShelf({ label, children, className = '', alignToCover = false }: HorizontalShelfProps) {
    const viewport = useRef<HTMLDivElement>(null);
    const [edges, setEdges] = useState({ previous: false, next: false });
    const update = useCallback(() => {
        const element = viewport.current;
        const shelf = element?.parentElement;
        if (!element || !shelf) return;
        const previous = element.scrollLeft > 2;
        const next = element.scrollLeft + element.clientWidth < element.scrollWidth - 2;
        const style = getComputedStyle(shelf);
        const sidebarInset = parseFloat(style.getPropertyValue('--navigation-inset')) || 0;
        const queueInset = parseFloat(style.getPropertyValue('--queue-inset')) || 0;
        const { left, right } = shelf.getBoundingClientRect();
        const scrollViewport = shelf.closest<HTMLElement>('[data-scroll-viewport]');
        const viewportRight = scrollViewport?.getBoundingClientRect().right ?? right;
        shelf.style.setProperty('--shelf-arrow-start', `${sidebarInset + ARROW_EDGE - left}px`);
        shelf.style.setProperty('--shelf-arrow-end', `${viewportRight - (window.innerWidth - queueInset - ARROW_EDGE)}px`);
        const obscuredLeft = sidebarInset + 16;
        const obscuredRight = window.innerWidth - queueInset - 16;
        for (const child of element.children) {
            const rect = child.getBoundingClientRect();
            const obscured = rect.right <= obscuredLeft || rect.left >= obscuredRight;
            if (obscured) child.setAttribute('data-shelf-obscured', '');
            else child.removeAttribute('data-shelf-obscured');
        }
        if (alignToCover) {
            const cover = element.querySelector<HTMLElement>('[data-shelf-cover]');
            if (cover) shelf.style.setProperty('--shelf-arrow-top', `${cover.getBoundingClientRect().top - element.getBoundingClientRect().top + cover.offsetHeight / 2}px`);
        }
        setEdges(current => current.previous === previous && current.next === next ? current : { previous, next });
    }, [alignToCover]);

    useLayoutEffect(() => {
        const element = viewport.current;
        if (!element) return;
        update();
        const observer = new ResizeObserver(update);
        observer.observe(element);
        if (element.parentElement?.parentElement) observer.observe(element.parentElement.parentElement);
        for (const child of element.children) observer.observe(child);
        return () => observer.disconnect();
    }, [children, update]);

    const move = (direction: number) => {
        const element = viewport.current;
        if (!element) return;
        const style = getComputedStyle(element);
        const contentWidth = element.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
        element.scrollBy({
            left: direction * Math.max(200, contentWidth),
            behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth',
        });
    };

    return <div className={`horizontal-shelf ${className}`}>
        <div ref={viewport} role="region" aria-label={label} tabIndex={0} className="horizontal-shelf-viewport" onScroll={update} onKeyDown={event => {
            if (event.target !== event.currentTarget || !['ArrowLeft', 'ArrowRight'].includes(event.key)) return;
            event.preventDefault();
            move(event.key === 'ArrowLeft' ? -1 : 1);
        }}>{children}</div>
        <button type="button" aria-label={`${label}：向左浏览`} disabled={!edges.previous} onClick={() => move(-1)} className="horizontal-shelf-arrow horizontal-shelf-previous"><svg aria-hidden="true" viewBox="0 0 24 48"><path d="M15 5 7 24 15 43" /></svg></button>
        <button type="button" aria-label={`${label}：向右浏览`} disabled={!edges.next} onClick={() => move(1)} className="horizontal-shelf-arrow horizontal-shelf-next"><svg aria-hidden="true" viewBox="0 0 24 48"><path d="m9 5 8 19-8 19" /></svg></button>
    </div>;
}
