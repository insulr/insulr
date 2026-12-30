<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { demos, frameUrl, loadFrame, stepId, targets, type Frame, type Link, type Rect, type Step } from "../demos";

const props = defineProps<{
  name?: string;
  frame?: string;
  crop?: string;
  alt?: string;
}>();

if (props.name ? !demos[props.name] : !props.frame) {
  throw new Error(props.name ? `AppDemo: no demos/${props.name}.json` : "AppDemo needs a name or a frame");
}

interface Zone {
  key: string;
  text: string;
  to?: string;
  area: number;
  style: Record<string, string>;
}

const fallback: Frame = { width: 1280, height: 800, tooltips: [] };
const pct = (ratio: number) => `${ratio * 100}%`;

const steps = computed<Step[]>(() => (props.name ? demos[props.name].steps : [{ frame: props.frame! }]));
const current = ref(stepId(steps.value[0]));
const step = computed(() => steps.value.find((s) => stepId(s) === current.value) ?? steps.value[0]);
const usesKeys = computed(() => steps.value.some((s) => s.keys || s.back));

const loaded = reactive(new Map<string, Frame>());
const info = computed(() => loaded.get(step.value.frame) ?? fallback);

const view = computed<Rect>(() => {
  if (step.value.crop) return step.value.crop;
  const given = props.crop?.split(/[\s,]+/).map(Number);
  if (given?.length === 4 && given.every(Number.isFinite)) return given as Rect;
  return [0, 0, info.value.width, info.value.height];
});
const canvasStyle = computed(() => {
  const [x, y, width, height] = view.value;
  return {
    left: pct(-x / width),
    top: pct(-y / height),
    width: pct(info.value.width / width),
    height: pct(info.value.height / height),
  };
});

function matches(link: Link, text: string) {
  if (link.tooltip === undefined) return false;
  return link.tooltip.endsWith("*") ? text.startsWith(link.tooltip.slice(0, -1)) : text === link.tooltip;
}

const zones = computed<Zone[]>(() => {
  const { width, height, tooltips } = info.value;
  const links = step.value.links ?? [];
  const counts = new Map<Link, number>();
  const zone = (text: string, to: string | undefined, [x, y, w, h]: Rect, index: number): Zone => ({
    key: `${current.value}:${index}`,
    text,
    to,
    area: w * h,
    style: { left: pct(x / width), top: pct(y / height), width: pct(w / width), height: pct(h / height) },
  });
  const all = tooltips.map((tip, index) => {
    const link = links.find((candidate) => {
      if (!matches(candidate, tip.text)) return false;
      const count = (counts.get(candidate) ?? 0) + 1;
      counts.set(candidate, count);
      return candidate.nth === undefined || candidate.nth === count;
    });
    return zone(tip.text, link?.to, [tip.x, tip.y, tip.width, tip.height], index);
  });
  for (const link of links) {
    if (link.rect) all.push(zone(link.label ?? "", link.to, link.rect, all.length));
  }
  return all.sort((a, b) => Number(Boolean(a.to)) - Number(Boolean(b.to)) || b.area - a.area);
});

const alt = computed(() => {
  const { title, hint } = step.value;
  if (!title) return props.alt ?? "Insulr's window";
  return hint ? `${title}. ${hint.replace(/<[^>]+>/g, "")}` : title;
});

const root = ref<HTMLDialogElement>();
const stage = ref<HTMLElement>();
const windowEl = ref<HTMLElement>();
const tipEl = ref<HTMLElement>();
const expanded = ref(false);
const tip = reactive({ text: "", shown: false, left: 0, top: 0 });
let tipTimer = 0;

function showTip(event: Event, text: string, delay = 500) {
  const target = event.currentTarget as HTMLElement;
  clearTimeout(tipTimer);
  if (!text) return;
  tipTimer = window.setTimeout(async () => {
    tip.text = text;
    await nextTick();
    const bounds = windowEl.value?.getBoundingClientRect();
    const box = tipEl.value;
    if (!bounds || !box || !target.isConnected) return;
    const at = target.getBoundingClientRect();
    const center = (Math.max(at.left, bounds.left) + Math.min(at.right, bounds.right)) / 2 - bounds.left;
    tip.left = Math.max(4, Math.min(center - box.offsetWidth / 2, bounds.width - box.offsetWidth - 4));
    const below = Math.min(at.bottom, bounds.bottom) - bounds.top + 6;
    const above = Math.max(at.top, bounds.top) - bounds.top - box.offsetHeight - 6;
    tip.top = below + box.offsetHeight > bounds.height && above >= 0 ? above : below;
    tip.shown = true;
  }, delay);
}

function hideTip() {
  clearTimeout(tipTimer);
  tip.shown = false;
}

function go(id: string) {
  const within = root.value?.contains(document.activeElement);
  hideTip();
  current.value = id;
  if (within) nextTick(() => stage.value?.focus({ preventScroll: true }));
}

function onKey(event: KeyboardEvent) {
  if (event.key === "Escape") {
    if (!expanded.value && step.value.back) {
      event.preventDefault();
      go(step.value.back);
    }
    return;
  }
  const combo = [event.ctrlKey && "ctrl", event.altKey && "alt", event.shiftKey && "shift", event.key.toLowerCase()]
    .filter(Boolean)
    .join("+");
  const to = step.value.keys?.[combo];
  if (to) {
    event.preventDefault();
    go(to);
  }
}

function settle() {
  root.value?.setAttribute("open", "");
  expanded.value = false;
  hideTip();
}

function expand() {
  const dialog = root.value;
  if (!dialog) return;
  hideTip();
  dialog.close();
  dialog.showModal();
  expanded.value = true;
}

function collapse() {
  root.value?.close();
  settle();
}

function onCancel(event: Event) {
  if (step.value.back) {
    event.preventDefault();
    go(step.value.back);
  }
}

function onClose() {
  if (!root.value?.matches(":modal")) settle();
}

function onRootClick(event: MouseEvent) {
  if (expanded.value && event.target === root.value) collapse();
}

onMounted(() => {
  watch(
    () => step.value,
    (now) => {
      loadFrame(now.frame).then(
        (frame) => loaded.set(now.frame, frame),
        (error) => console.warn(error),
      );
      const next = steps.value[steps.value.indexOf(now) + 1];
      const ahead = new Set(next ? [...targets(now), stepId(next)] : targets(now));
      for (const other of steps.value) {
        if (ahead.has(stepId(other))) new Image().src = frameUrl(other.frame);
      }
    },
    { immediate: true },
  );
});

onBeforeUnmount(() => clearTimeout(tipTimer));
</script>

<template>
  <dialog
    ref="root"
    open
    class="app-demo"
    :role="expanded ? undefined : 'group'"
    aria-label="Insulr, shown from a capture"
    :style="{ '--ratio': view[2] / view[3] }"
    @keydown="onKey"
    @cancel="onCancel"
    @close="onClose"
    @click="onRootClick"
  >
    <div class="inner">
      <div ref="windowEl" class="window">
        <div
          ref="stage"
          class="stage"
          :style="{ aspectRatio: `${view[2]} / ${view[3]}` }"
          :tabindex="usesKeys ? 0 : -1"
        >
          <div class="canvas" :style="canvasStyle">
            <Transition name="swap">
              <img :key="step.frame" :src="frameUrl(step.frame)" :alt="alt" draggable="false" />
            </Transition>
            <button
              v-if="step.back"
              class="backdrop"
              type="button"
              aria-label="Close"
              @click="go(step.back)"
            />
            <template v-for="zone in zones" :key="zone.key">
              <button
                v-if="zone.to"
                class="zone spot"
                type="button"
                :aria-label="zone.text"
                :style="zone.style"
                @click.stop="go(zone.to)"
                @pointerenter="showTip($event, zone.text)"
                @pointerleave="hideTip"
                @focus="showTip($event, zone.text, 0)"
                @blur="hideTip"
              />
              <span
                v-else
                class="zone"
                :style="zone.style"
                @pointerenter="showTip($event, zone.text)"
                @pointerleave="hideTip"
              />
            </template>
          </div>
        </div>
        <div
          ref="tipEl"
          class="tip"
          role="tooltip"
          :class="{ shown: tip.shown }"
          :style="{ left: `${tip.left}px`, top: `${tip.top}px` }"
        >
          {{ tip.text }}
        </div>
      </div>

      <div class="footer" :class="{ stepped: steps.length > 1 }">
        <div v-if="steps.length > 1" class="steps" role="group" aria-label="Steps">
          <button
            v-for="s in steps"
            :key="stepId(s)"
            type="button"
            :aria-current="stepId(s) === current ? 'step' : undefined"
            @click="go(stepId(s))"
          >
            {{ s.label ?? stepId(s) }}
          </button>
        </div>
        <button
          class="expand"
          type="button"
          :aria-label="expanded ? 'Back to the page' : 'Enlarge'"
          :title="expanded ? 'Back to the page' : 'Enlarge'"
          @click="expanded ? collapse() : expand()"
        >
          <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">
            <path
              v-if="expanded"
              d="M6.5 2v4.5H2M9.5 14V9.5H14M6.5 6.5 2 2M9.5 9.5 14 14"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
            <path
              v-else
              d="M2 6.5V2h4.5M14 9.5V14H9.5M2 2l4.5 4.5M14 14 9.5 9.5"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        </button>
        <div v-if="step.title || step.hint || $slots.default" class="caption" aria-live="polite">
          <p v-if="step.title" class="title">{{ step.title }}</p>
          <p v-if="step.hint" class="hint" v-html="step.hint" />
          <p v-else-if="$slots.default" class="hint"><slot /></p>
        </div>
      </div>
    </div>
  </dialog>
</template>

<style scoped>
.app-demo {
  --spot: #c061cb;
  position: static;
  display: block;
  width: auto;
  max-width: none;
  height: auto;
  max-height: none;
  margin: 24px 0;
  padding: 0;
  border: 0;
  overflow: visible;
  background: none;
  color: inherit;
}
.app-demo:modal {
  position: fixed;
  inset: 0;
  display: grid;
  place-items: center;
  width: 100vw;
  height: 100dvh;
  margin: 0;
  padding: 24px;
  overflow: auto;
  background: var(--vp-c-bg);
}
.app-demo::backdrop {
  background: var(--vp-c-bg);
}
.inner {
  width: 100%;
}
.app-demo:modal .inner {
  width: min(100%, calc((100dvh - 200px) * var(--ratio)));
}

.window {
  position: relative;
}
.stage {
  position: relative;
  overflow: hidden;
  border-radius: 8px;
  background: var(--vp-c-bg-soft);
  box-shadow:
    0 0 0 1px var(--vp-c-divider),
    0 14px 32px -14px rgb(0 0 0 / 0.4);
}
.stage:focus-visible {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: 3px;
}
.canvas {
  position: absolute;
}
.canvas img {
  position: absolute;
  inset: 0;
  width: 100%;
  max-width: none;
  height: 100%;
  margin: 0;
  user-select: none;
}
.swap-leave-active {
  z-index: 1;
  transition: opacity 180ms ease-out;
}
.swap-leave-to {
  opacity: 0;
}

.backdrop {
  position: absolute;
  inset: 0;
  z-index: 2;
}
.zone {
  position: absolute;
  z-index: 3;
}
.spot {
  border: 2px solid var(--spot);
  border-radius: 6px;
  animation: beckon 2.4s ease-out 1s infinite;
}
.spot:hover {
  background: color-mix(in srgb, var(--spot) 18%, transparent);
}
.spot:focus-visible {
  outline: 2px solid #fff;
  outline-offset: 1px;
}
@keyframes beckon {
  0% {
    box-shadow: 0 0 0 0 color-mix(in srgb, var(--spot) 60%, transparent);
  }
  45%,
  100% {
    box-shadow: 0 0 0 10px transparent;
  }
}

.tip {
  position: absolute;
  z-index: 4;
  max-width: min(340px, 90%);
  padding: 5px 10px;
  border-radius: 8px;
  background: #121214;
  box-shadow: 0 0 0 1px rgb(255 255 255 / 0.14);
  color: #fff;
  font-size: 13px;
  line-height: 1.4;
  pointer-events: none;
  opacity: 0;
  transition: opacity 120ms;
}
.tip.shown {
  opacity: 1;
}

.footer {
  display: grid;
  grid-template-columns: 1fr auto;
  gap: 8px 12px;
  align-items: start;
  margin-top: 12px;
}
.steps {
  display: flex;
  grid-area: 1 / 1;
  flex-wrap: wrap;
  gap: 6px;
}
.steps button {
  padding: 6px 11px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 999px;
  color: var(--vp-c-text-2);
  font-size: 13px;
  line-height: 1;
  transition:
    color 120ms,
    border-color 120ms;
}
.steps button:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-text-1);
}
.steps button[aria-current] {
  border-color: transparent;
  background: var(--vp-c-brand-soft);
  color: var(--vp-c-brand-1);
}
.expand {
  display: grid;
  grid-area: 1 / 2;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: 6px;
  color: var(--vp-c-text-2);
}
.expand:hover {
  background: var(--vp-c-default-soft);
  color: var(--vp-c-text-1);
}

.caption {
  grid-area: 1 / 1;
  padding-top: 2px;
}
.stepped .caption {
  grid-area: 2 / 1 / 3 / 3;
  min-height: 5.4em;
  padding-top: 0;
}
.title {
  margin: 0;
  font-weight: 600;
  line-height: 1.5;
}
.hint {
  margin: 2px 0 0;
  color: var(--vp-c-text-2);
  font-size: 14px;
  line-height: 1.6;
}

@media (prefers-reduced-motion: reduce) {
  .spot {
    animation: none;
  }
  .swap-leave-active,
  .tip {
    transition: none;
  }
}
</style>
