<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { setLocale, type AppLocale } from '../i18n'

const { t, locale } = useI18n()
const current = computed(() => (locale.value === 'zh-CN' ? 'zh-CN' : 'en') as AppLocale)
function pick(next: AppLocale) {
  setLocale(next)
}
</script>

<template>
  <div class="locale-switch segmented" role="group" :aria-label="t('lang.switch')">
    <button type="button" class="locale-btn" :class="{ active: current === 'zh-CN' }" :aria-pressed="current === 'zh-CN'" @click="pick('zh-CN')">{{ t('lang.zh') }}</button>
    <button type="button" class="locale-btn" :class="{ active: current === 'en' }" :aria-pressed="current === 'en'" @click="pick('en')">{{ t('lang.en') }}</button>
  </div>
</template>
