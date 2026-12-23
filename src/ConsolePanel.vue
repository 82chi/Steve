<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { ArrowDown, CircleAlert, Copy, Eraser, ExternalLink, Maximize2, Minimize2, Terminal } from '@lucide/vue'
import StatusChip from './StatusChip.vue'
import type { Project } from './domain'
import { browserLaunchFailed, canOpen, displayedUrl, displayStatus, portDetail } from './domain'

const props = defineProps<{ project?: Project; focused: boolean; cerebro: boolean }>()
const endpointWarning = computed(() => props.project ? portDetail(props.project) : '')
const hasStatusMessage = computed(() => {
  const project = props.project
  return !!project && !!(project.detail || endpointWarning.value || browserLaunchFailed(project) || project.httpState === 'unavailable')
})
const emit = defineEmits<{ focus: []; clear: []; open: []; notify: [title: string, detail: string] }>()
const scroller = ref<HTMLElement>()
const following = ref(true)
const positions = new Map<string, { y: number; follow: boolean }>()
let observer: ResizeObserver | undefined

function onScroll() {
  const el = scroller.value
  const id = props.project?.id
  if (!el || !id) return
  following.value = el.scrollHeight - el.scrollTop - el.clientHeight < 14
  positions.set(id, { y: el.scrollTop, follow: following.value })
}

function latest() {
  const el = scroller.value
  if (!el) return
  const id = props.project?.id
  el.scrollTop = el.scrollHeight
  following.value = true
  if (id) positions.set(id, { y: el.scrollTop, follow: true })
}

watch(() => props.project?.id, async (id) => {
  const previous = id ? positions.get(id) : undefined
  following.value = previous?.follow ?? true
  await nextTick()
  if (id !== props.project?.id || !scroller.value) return
  if (following.value) latest()
  else scroller.value.scrollTop = previous?.y ?? 0
})

watch(() => props.project?.logs, async () => {
  await nextTick()
  if (following.value) latest()
})

onMounted(() => {
  if (!scroller.value) return
  observer = new ResizeObserver(() => { if (following.value) latest() })
  observer.observe(scroller.value)
})
onUnmounted(() => observer?.disconnect())

function clear() {
  following.value = true
  if (props.project) positions.delete(props.project.id)
  emit('clear')
  void nextTick(latest)
}

async function copyLogs() {
  const selection = window.getSelection()
  const fromConsole = selection?.anchorNode && selection.focusNode && scroller.value?.contains(selection.anchorNode)
    && scroller.value.contains(selection.focusNode)
  const text = (fromConsole ? selection?.toString() : '') || props.project?.logs
    .map(log => '[' + log.time + '] [' + log.source + '] ' + log.text).join('\n')
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    emit('notify', 'Logs copied', props.project?.name ?? '')
  } catch {
    emit('notify', 'Clipboard unavailable', 'Select the log text and use your system copy shortcut.')
  }
}
</script>

<template>
  <section class="console-panel" aria-labelledby="console-title">
    <div class="console-toolbar">
      <div class="console-heading">
        <Terminal :size="22" aria-hidden="true" />
        <h2 id="console-title">Console</h2>
        <span v-if="project" class="console-project" :title="project.name">{{ project.name }}</span>
      </div>
      <div class="console-tools">
        <button type="button" class="icon-button" title="Copy logs" aria-label="Copy logs" :disabled="!project?.logs.length" @click="copyLogs"><Copy :size="17" /></button>
        <button type="button" class="icon-button" title="Clear logs" aria-label="Clear logs" :disabled="!project?.logs.length" @click="clear"><Eraser :size="18" /></button>
        <span class="tool-rule"></span>
        <button type="button" class="icon-button layout-button"
          :title="focused ? 'Restore layout' : 'Expand Console'" :aria-label="focused ? 'Restore layout' : 'Expand Console'"
          :aria-pressed="focused" @click="emit('focus')">
          <Minimize2 v-if="focused" :size="19" /><Maximize2 v-else :size="19" />
        </button>
      </div>
    </div>

    <div v-if="project && (focused || hasStatusMessage)" class="console-status" :class="{ 'status-message': hasStatusMessage }">
      <StatusChip :status="displayStatus(project)" :cerebro="cerebro" />
      <span v-if="project.detail" class="console-detail" role="status">{{ project.detail }}</span>
      <template v-else-if="project.httpState === 'unavailable'">
        <span class="console-detail warning-text" role="status"><CircleAlert :size="15" /> HTTP unavailable. The process is still running.</span>
      </template>
      <template v-else-if="browserLaunchFailed(project)">
        <span class="console-detail warning-text"><CircleAlert :size="15" /> Browser launch failed.</span>
        <button type="button" class="inline-button" :disabled="!canOpen(project)" @click="emit('open')">Open again <ExternalLink :size="13" /></button>
      </template>
      <button v-else-if="canOpen(project)" type="button" class="inline-button" @click="emit('open')">
        {{ displayedUrl(project) }} <ExternalLink :size="13" />
      </button>
      <span v-if="endpointWarning" class="console-detail warning-text" role="status">{{ endpointWarning }}</span>
    </div>

    <div v-if="project?.actualUrl && project.actualUrl !== project.url" class="console-status actual-endpoint">
      <span>Configured: {{ project.url }}</span><strong>Actual: {{ project.actualUrl }}</strong>
    </div>
    <div class="console-screen">
      <div class="console-screen-head">
        <span>Process output</span>
        <span class="stream-legend"><span>stdout</span><span>stderr</span></span>
      </div>
      <div ref="scroller" class="log-scroll" role="region" aria-label="Console output" tabindex="0" @scroll="onScroll">
        <div v-if="!project?.logs.length" class="empty-console">
          <Terminal :size="26" aria-hidden="true" />
          <strong>{{ project ? 'No output yet' : 'No project selected' }}</strong>
          <span>{{ project ? (project.status === 'running' ? 'New output will appear here.' : 'Babysit this project to see its logs.') : 'Select or add a repository to view its logs.' }}</span>
        </div>
        <ol v-else class="log-lines" aria-label="Log lines">
          <li v-for="line in project.logs" :key="line.id" class="log-line" :class="[line.tone, 'source-' + line.source]" :data-stream="line.source">
            <time>{{ line.time }}</time><span class="line-source">{{ line.source }}</span><span class="line-text">{{ line.text || ' ' }}</span>
          </li>
        </ol>
      </div>
      <div v-if="!following" class="jump-wrap">
        <button type="button" class="jump-to-latest" @click="latest"><ArrowDown :size="14" /> Jump to latest</button>
      </div>
    </div>
  </section>
</template>
