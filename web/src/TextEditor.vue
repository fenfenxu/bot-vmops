<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { basicSetup, EditorView } from 'codemirror'
import { EditorState } from '@codemirror/state'
const props = defineProps<{ modelValue: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const host = ref<HTMLElement>()
let view: EditorView | undefined
onMounted(() => {
  view = new EditorView({ parent: host.value, state: EditorState.create({ doc: props.modelValue, extensions: [basicSetup,
    EditorView.lineWrapping, EditorView.updateListener.of(update => { if (update.docChanged) emit('update:modelValue', update.state.doc.toString()) }),
    EditorView.theme({ '&': { height: '100%', fontSize: '13px', backgroundColor: 'var(--color-surface)', color: 'var(--color-text)' }, '.cm-scroller': { overflow: 'auto', fontFamily: 'SFMono-Regular, Consolas, monospace' }, '.cm-content': { padding: '16px 0' }, '.cm-gutters': { backgroundColor: 'var(--color-surface-muted)', border: 'none', color: 'var(--color-faint)' }, '.cm-focused': { outline: 'none' } })
  ] }) })
})
watch(() => props.modelValue, value => { if (view && view.state.doc.toString() !== value) view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: value } }) })
onBeforeUnmount(() => view?.destroy())
</script>
<template><div ref="host" class="file-editor-code" /></template>
