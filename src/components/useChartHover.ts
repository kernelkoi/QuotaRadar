import { nextTick, ref } from 'vue';
import { placeTip, type TipBounds } from './chartMath';

/** 悬停位置（SVG viewBox 坐标） */
export interface HoverPos {
  x: number;
  y: number;
}

/** 指针略出绘图区（压在边框上）仍视为悬停 */
const EDGE = 4;

/** 图表给出的几何信息（viewBox 坐标）：绘图区横向范围、提示框允许的纵向范围 */
export interface HoverPlot {
  left: number;
  width: number;
  viewW: number;
  top: number;
  bottom: number;
}

/**
 * 两个图表共用的悬停逻辑：把指针位置换算成 viewBox 坐标（横向限制在绘图区内），
 * 并按 placeTip 给提示框定位。
 * 提示框是 .chart-wrap 里的绝对定位元素，位置用 CSS 像素，与 SVG 的 getBoundingClientRect 同一坐标系。
 */
export function useChartHover(plot: () => HoverPlot) {
  const svgEl = ref<SVGSVGElement | null>(null);
  const tipEl = ref<HTMLElement | null>(null);
  const hover = ref<HoverPos | null>(null);
  const tipPos = ref({ left: 0, top: 0 });

  async function onPointerMove(e: PointerEvent) {
    const el = svgEl.value;
    if (!el) return;
    const { left, width, viewW, top, bottom } = plot();
    const rect = el.getBoundingClientRect();
    if (!rect.width) return;
    const k = viewW / rect.width; // CSS 像素 → viewBox 坐标
    const cx = e.clientX - rect.left;
    const cy = e.clientY - rect.top;
    const x = cx * k;
    // 压在纵轴标签等绘图区之外的位置不显示
    if (x < left - EDGE || x > left + width + EDGE) {
      hover.value = null;
      return;
    }
    hover.value = { x, y: cy * k };
    // 等提示框按新内容渲染后再量尺寸定位；两次更新都在同一帧内完成，不会先画在旧位置
    await nextTick();
    if (!hover.value) return;
    const tip = tipEl.value;
    const bounds: TipBounds = { w: rect.width, h: rect.height, top: top / k, bottom: bottom / k };
    tipPos.value = placeTip(cx, cy, bounds, tip?.offsetWidth ?? 0, tip?.offsetHeight ?? 0);
  }

  function onPointerLeave() {
    hover.value = null;
  }

  return { svgEl, tipEl, hover, tipPos, onPointerMove, onPointerLeave };
}
