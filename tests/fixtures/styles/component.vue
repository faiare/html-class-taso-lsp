<script setup lang="ts">
const text = "<style>.in-script {}</style>"
</script>

<template>
  <!-- <style>.in-comment {}</style> -->
  <p class="a" title="<style>.in-attribute {}</style>">{{ text }}</p>
</template>

<style lang='scss' scoped>
.list { &-item { color: red; } }
</style>

<style module>.module { color: red }</style>
<style lang="sass">
.sass
  color: red
</style>
<style>
:deep(.inner) { color: v-bind('theme.color') }
</style>
