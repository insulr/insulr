<script setup lang="ts">
import { useData, withBase } from "vitepress";
import DefaultTheme from "vitepress/theme";

const { frontmatter } = useData();
</script>

<template>
  <DefaultTheme.Layout>
    <template #doc-before>
      <p v-if="frontmatter.stub" class="stub">This page is an outline. It hasn't been written yet.</p>
    </template>
    <template #home-hero-info-before>
      <img class="hero-logo" :src="withBase('/logo.svg')" alt="" />
    </template>
  </DefaultTheme.Layout>
</template>

<style scoped>
.stub {
  margin: 0 0 24px;
  padding: 10px 14px;
  border: 1px dashed var(--vp-c-divider);
  border-radius: 8px;
  color: var(--vp-c-text-2);
  font-size: 14px;
}
</style>
