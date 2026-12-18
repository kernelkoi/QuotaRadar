import { onMounted, onUnmounted, ref } from 'vue';

// 以容器实际像素宽度作为 SVG viewBox 宽度、高度固定，避免宽屏下固定 viewBox 被等比放大得过高
export function useChartWidth(fallback: number) {
  const wrap = ref<HTMLElement | null>(null);
  const width = ref(fallback);
  let ro: ResizeObserver | null = null;
  onMounted(() => {
    const el = wrap.value;
    if (!el) return;
    const update = () => {
      const w = Math.round(el.clientWidth);
      if (w > 0 && w !== width.value) width.value = Math.max(320, w);
    };
    update();
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(update);
      ro.observe(el);
    }
  });
  onUnmounted(() => ro?.disconnect());
  return { wrap, width };
}
