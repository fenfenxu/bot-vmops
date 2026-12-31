<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { readPreference, setPreference, subscribeTheme, type ThemePreference } from '../theme'

const { t } = useI18n()
const options: ThemePreference[] = ['light', 'dark', 'system']
const current = ref<ThemePreference>(readPreference())
const open = ref(false)
const root = ref<HTMLElement>()
const stop = subscribeTheme(() => { current.value = readPreference() })

function toggle() { open.value = !open.value }
function pick(next: ThemePreference) {
  setPreference(next)
  current.value = next
  open.value = false
}
function onPointer(event: MouseEvent) {
  const node = event.target
  if (!(node instanceof Node) || !root.value?.contains(node)) open.value = false
}
function onKey(event: KeyboardEvent) {
  if (event.key === 'Escape') open.value = false
}
onMounted(() => {
  document.addEventListener('click', onPointer)
  document.addEventListener('keydown', onKey)
})
onBeforeUnmount(() => {
  stop()
  document.removeEventListener('click', onPointer)
  document.removeEventListener('keydown', onKey)
})
</script>

<template>
  <div ref="root" class="theme-switch" :class="{ open }">
    <button type="button" class="theme-switch-toggle" :aria-expanded="open" aria-haspopup="true" :aria-label="t('theme.switch')" @click.stop="toggle">{{ t(`theme.${current}`) }}</button>
    <div v-show="open" class="theme-switch-menu" role="group" :aria-label="t('theme.switch')">
      <button v-for="option in options" :key="option" type="button" :class="{ active: current === option }" :aria-pressed="current === option" @click="pick(option)">{{ t(`theme.${option}`) }}</button>
    </div>
  </div>
</template>
