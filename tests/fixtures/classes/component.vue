<script setup lang="ts">
import { cn } from "no";
const props = defineProps<{ class?: string }>();
const all = cn("«from script»", <string>props.class);
const html = '<p class="no">';
</script>

<template>
  <!-- <p class="no"> -->
  <p class="«static»" :class="'«one two»'">{{ cn('«shown»') }} {{ 'no' }}</p>
  <p :class="no" v-if="false" />
  <p :class="{ ‹active›: isActive, '«text-red [&>p]:mt-1»': hasError === 'no', [`«btn-${size} x»`]: true, ‹short› }"></p>
  <p v-bind:class="[base, isOn ? '«on»' : '«off»', { ‹big›: size > 1 }, `«a ${wide && '«w-full»'} b»`]"></p>
  <p :class="{ sm: '«text-sm»', lg: '«text-lg»' }[size]" @click="go('no')" :title="'no'"></p>
  <Title :class="cn('«inner»', x)" @click="el.className = cn('«clicked»')">text</Title>
  <template v-if="ok"><p class="«nested»"></p></template>
  <p :class='kind === "no" && "«yes»"' :[key]="'no'" :style="{ no: 'no' }"></p>
</template>

<i18n>
{"a": "<p class='no'>"}
</i18n>

<style scoped>.a { content: '<p class="no">' }</style>
