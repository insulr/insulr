<script setup lang="ts">
import { useId, useSlots } from "vue";
import Platform from "./Platform.vue";

const slots = useSlots();
const group = useId();
const platforms = () => (slots.default?.() ?? []).filter((node) => node.type === Platform);
</script>

<template>
  <div class="platforms" role="group" aria-label="Your system">
    <template v-for="(platform, index) in platforms()" :key="index">
      <!-- An attribute, as setting the property would undo a pick made before this script ran. -->
      <label>
        <input type="radio" :name="group" :checked.attr="index === 0 || undefined" />
        <span>{{ platform.props?.name }}</span>
      </label>
      <div class="platform">
        <component :is="platform" />
      </div>
    </template>
  </div>
</template>

<style scoped>
.platforms {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin: 16px 0;
}

/* Picking is all in the styles, so it works without scripts. A browser that
   doesn't know :has shows every system's. */
.platform {
  order: 1;
  flex: 0 0 100%;
  min-width: 0;
}

label:not(:has(:checked)) + .platform {
  display: none;
}

label {
  position: relative;
  cursor: pointer;
}

input {
  position: absolute;
  inset: 0;
  opacity: 0;
  cursor: pointer;
}

span {
  display: block;
  padding: 4px 14px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 20px;
  color: var(--vp-c-text-2);
  font-size: 14px;
  font-weight: 500;
  transition:
    border-color 0.25s,
    color 0.25s;
}

label:hover span {
  color: var(--vp-c-text-1);
}

input:checked + span {
  border-color: var(--vp-c-brand-1);
  background: var(--vp-c-brand-soft);
  color: var(--vp-c-brand-1);
}

input:focus-visible + span {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: 2px;
}

@media (forced-colors: active) {
  input:checked + span {
    forced-color-adjust: none;
    border-color: SelectedItem;
    background: SelectedItem;
    color: SelectedItemText;
  }
}
</style>
