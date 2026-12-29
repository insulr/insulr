<script setup lang="ts">
import { useData, withBase } from "vitepress";
import { onMounted, ref, watch } from "vue";

defineProps<{ alt: string }>();

const { isDark } = useData();
const video = ref<HTMLVideoElement>();
const src = ref<string>();
const playing = ref(false);
const hovered = ref(false);
const focused = ref(false);

const file = (theme: string, ext: string) => withBase(`/screencast-${theme}.${ext}`);
const theme = (dark: boolean) => (dark ? "dark" : "light");
const posters = {
  "--light": `url(${file("light", "webp")})`,
  "--dark": `url(${file("dark", "webp")})`,
};

onMounted(() => {
  src.value = file(theme(isDark.value), "mp4");
});

function focus(event: FocusEvent) {
  focused.value = (event.target as HTMLElement).matches(":focus-visible");
}

watch(isDark, (dark) => {
  const el = video.value;
  if (!el || !src.value) return;
  const at = el.currentTime;
  el.addEventListener("loadedmetadata", () => (el.currentTime = at), { once: true });
  src.value = file(theme(dark), "mp4");
});
</script>

<template>
  <div
    class="screencast"
    :class="{ playing }"
    :style="posters"
    @mouseenter="hovered = true"
    @mouseleave="hovered = false"
  >
    <video
      ref="video"
      :src="src"
      :aria-label="alt"
      :controls="hovered || focused"
      tabindex="0"
      width="1328"
      height="908"
      autoplay
      muted
      loop
      playsinline
      @playing="playing = true"
      @focus="focus"
      @blur="focused = false"
    />
  </div>
</template>

<style scoped>
.screencast {
  aspect-ratio: 1328 / 908;
  background: var(--light) center / cover no-repeat;
}

.dark .screencast {
  background-image: var(--dark);
}

.screencast.playing {
  background: none;
}

video {
  display: block;
  width: 100%;
  height: 100%;
}
</style>
