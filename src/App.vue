<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import {
  AlertCircle, ArrowUpRight, CalendarDays, Check, Code, ExternalLink, FolderOpen, GripHorizontal, GripVertical,
  Layers3, MoreHorizontal, Pencil, Play, Plus, Radio, RotateCw, Search, Square, Terminal, Trash2, X,
} from '@lucide/vue'
import type { FolderChoice, Project, Snapshot, SteveService } from './domain'
import { canOpen, displayedUrl, displayStatus, isActive } from './domain'
import StatusChip from './StatusChip.vue'
import ConsolePanel from './ConsolePanel.vue'
import RepoDialog from './RepoDialog.vue'

const props = defineProps<{ service: SteveService }>()
const state = shallowRef<Snapshot>({ ready: false, projects: [] })
const selectedId = ref('')
const query = ref('')
const modeStorageKey = 'steve.display-mode'
const cerebro = ref((localStorage.getItem(modeStorageKey) ?? (props.service.native ? 'cerebro' : 'normal')) === 'cerebro')

function setMode(mode: 'normal' | 'cerebro') {
  cerebro.value = mode === 'cerebro'
  localStorage.setItem(modeStorageKey, mode)
}
const focused = ref(false)
const split = ref(36)
const layout = ref<HTMLElement>()
const repoScroll = ref<HTMLElement>()
const editor = ref<{ project?: Project; folder?: FolderChoice }>()
const confirmLaunch = ref<Project>()
const restartLaunch = ref(false)
const launchDialog = ref<HTMLDialogElement>()
const launching = ref(false)
let detachDrop: (() => void) | undefined
const confirmRemove = ref<Project>()
const removeDialog = ref<HTMLDialogElement>()
const menu = ref<{ id: string; left: number; top: number; above: boolean }>()
const menuPanel = ref<HTMLElement>()
const notice = ref<{ title: string; detail: string; error?: boolean }>()
const hat = import.meta.env.BASE_URL + 'hat.svg'
let dispose: (() => void) | undefined
let lastNotice = 0
let noticeTimer: ReturnType<typeof setTimeout> | undefined
let previousFocus: HTMLElement | null = null
let dragStart: { y: number; split: number; height: number } | undefined
const repoDrag = ref<{ id: string; pointer: number; y: number; target?: string }>()
const reordering = ref(false)

const selected = computed(() => state.value.projects.find(project => project.id === selectedId.value))
const menuProject = computed(() => state.value.projects.find(project => project.id === menu.value?.id))
const runningCount = computed(() => state.value.projects.filter(project => project.status === 'running').length)
const filtered = computed(() => {
  const match = query.value.trim().toLowerCase()
  return state.value.projects.filter(project => [project.name, project.folder, project.url].some(value => value.toLowerCase().includes(match)))
})
const canReorder = computed(() => !query.value.trim() && !reordering.value && state.value.projects.length > 1)
watch(canReorder, allowed => { if (!allowed) repoDrag.value = undefined })

onMounted(() => {
  dispose = props.service.subscribe(value => {
    state.value = value
    if (!value.projects.some(project => project.id === selectedId.value)) selectedId.value = value.projects[0]?.id ?? ''
    if (value.notice && value.notice.id !== lastNotice) {
      lastNotice = value.notice.id
      notify(value.notice.title, value.notice.detail, value.notice.tone === 'error')
    }
  })
  detachDrop = props.service.onFolder?.(folder => {
    if (confirmLaunch.value || confirmRemove.value) return
    if (editor.value) editor.value = { ...editor.value, folder }
    else {
      openEditor()
      editor.value = { folder }
    }
  })
  void props.service.initialize()
  window.addEventListener('resize', closeMenuOnResize)
  window.addEventListener('keydown', onGlobalKey)
})
onBeforeUnmount(() => {
  dispose?.()
  detachDrop?.()
  window.removeEventListener('resize', closeMenuOnResize)
  window.removeEventListener('keydown', onGlobalKey)
  clearTimeout(noticeTimer)
})

function notify(title: string, detail: string, error = false) {
  notice.value = { title, detail, error }
  clearTimeout(noticeTimer)
  noticeTimer = setTimeout(() => { notice.value = undefined }, 4400)
}

function closeMenu(restore = false) {
  if (!menu.value) return
  menu.value = undefined
  if (restore) void nextTick(() => previousFocus?.focus())
}
function closeMenuOnResize() { closeMenu() }
function onGlobalKey(event: KeyboardEvent) {
  if (event.key === 'Escape' && menu.value) {
    event.preventDefault()
    closeMenu(true)
  }
}

function positionMenu(id: string, anchor: DOMRect) {
  const roomBelow = window.innerHeight - anchor.bottom - 14
  const roomAbove = anchor.top - 14
  const above = roomBelow < (menuPanel.value?.offsetHeight ?? 210) && roomAbove > roomBelow
  const top = above ? anchor.top - 6 : anchor.bottom + 6
  menu.value = { id, left: Math.max(8, anchor.right - 192), top, above }
}

function onRepoScroll(event: Event) {
  if (!menu.value || !previousFocus) return
  const anchor = previousFocus.getBoundingClientRect()
  const list = (event.currentTarget as HTMLElement).getBoundingClientRect()
  if (!previousFocus.isConnected || anchor.bottom <= list.top || anchor.top >= list.bottom) {
    closeMenu()
    return
  }
  positionMenu(menu.value.id, anchor)
}

async function openMenu(project: Project, event: MouseEvent) {
  if (menu.value?.id === project.id) { closeMenu(true); return }
  previousFocus = event.currentTarget as HTMLElement
  positionMenu(project.id, previousFocus.getBoundingClientRect())
  await nextTick()
  menuPanel.value?.querySelector('button')?.focus({ preventScroll: true })
}

function openEditor(project?: Project) {
  if (project && isActive(project.status)) return
  if (!menu.value) previousFocus = document.activeElement as HTMLElement
  closeMenu()
  editor.value = { project }
}
function finishEditor(id?: string) {
  editor.value = undefined
  if (id) {
    selectedId.value = id
    query.value = ''
    void nextTick(() => {
      const row = document.getElementById('repo-' + id)
      row?.scrollIntoView({ block: 'nearest' })
      row?.querySelector<HTMLButtonElement>('.repo-identity')?.focus({ preventScroll: true })
    })
  } else {
    void nextTick(() => previousFocus?.focus())
  }
}

async function askRemove(project: Project) {
  if (isActive(project.status)) return
  closeMenu()
  confirmRemove.value = project
  await nextTick()
  removeDialog.value?.showModal()
}
function cancelRemove() {
  confirmRemove.value = undefined
  void nextTick(() => previousFocus?.focus())
}
async function remove() {
  const project = confirmRemove.value
  if (!project) return
  try { await props.service.remove(project.id) }
  catch (error) { confirmRemove.value = undefined; notify('Could not remove project', String(error), true); return }
  confirmRemove.value = undefined
  notify('Repository removed', project.name)
  await nextTick()
  document.getElementById('add-repo-button')?.focus()
}

function terminal(project: Project) {
  closeMenu(true)
  props.service.openTerminal(project.id)
}
async function start(project: Project, restart = false) {
  selectedId.value = project.id
  if (!menu.value) previousFocus = document.activeElement as HTMLElement
  closeMenu(!props.service.native)
  if (!props.service.native) {
    try {
      if (restart) await props.service.restart(project)
      else await props.service.start(project.id)
    } catch (error) {
      notify(restart ? 'Could not restart project' : 'Could not start project', String(error), true)
    }
    return
  }
  restartLaunch.value = restart
  confirmLaunch.value = project
  void nextTick(() => launchDialog.value?.showModal())
}

function dismissLaunch() {
  if (launching.value) return
  confirmLaunch.value = undefined
  void nextTick(() => previousFocus?.focus())
}

async function executeLaunch() {
  const project = confirmLaunch.value
  if (!project || launching.value) return
  launching.value = true
  try {
    if (restartLaunch.value) await props.service.restart(project)
    else await props.service.start(project.id, project)
    confirmLaunch.value = undefined
  } catch (error) {
    confirmLaunch.value = undefined
    notify(restartLaunch.value ? 'Could not restart project' : 'Could not start project', String(error), true)
  } finally {
    launching.value = false
  }
}
function stop(project: Project) {
  selectedId.value = project.id
  props.service.stop(project.id)
}

async function moveRepo(id: string, target: string) {
  if (!canReorder.value || id === target) return
  reordering.value = true
  try {
    await props.service.reorder(id, target)
    await nextTick()
    document.getElementById('repo-' + id)?.scrollIntoView({ block: 'nearest' })
  } catch (error) {
    notify('Could not reorder repositories', String(error), true)
  } finally {
    reordering.value = false
  }
}

function beginRepoDrag(id: string, event: PointerEvent) {
  if (!canReorder.value || !event.isPrimary || event.button !== 0) return
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId)
  repoDrag.value = { id, pointer: event.pointerId, y: event.clientY }
}

function moveRepoDrag(event: PointerEvent) {
  const drag = repoDrag.value
  if (drag?.pointer !== event.pointerId || Math.abs(event.clientY - drag.y) < 4 && !drag.target) return
  const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>('[data-repo-id]')
  drag.target = row && repoScroll.value?.contains(row) ? row.dataset.repoId : undefined
}

function releaseRepoDrag(event: PointerEvent) {
  if (repoDrag.value?.pointer !== event.pointerId) return
  moveRepoDrag(event)
  const drag = repoDrag.value
  repoDrag.value = undefined
  if (drag.target) void moveRepo(drag.id, drag.target)
}

function moveRepoKey(id: string, event: KeyboardEvent) {
  if (!canReorder.value || !['ArrowUp', 'ArrowDown'].includes(event.key)) return
  event.preventDefault()
  const projects = state.value.projects
  const index = projects.findIndex(project => project.id === id)
  const target = projects[index + (event.key === 'ArrowUp' ? -1 : 1)]
  if (target) void moveRepo(id, target.id)
}

function setSplit(value: number) { split.value = Math.max(19, Math.min(70, value)) }
function dragDivider(event: PointerEvent) {
  const el = event.currentTarget as HTMLElement
  const height = layout.value?.getBoundingClientRect().height ?? 0
  if (!height) return
  el.setPointerCapture(event.pointerId)
  dragStart = { y: event.clientY, split: split.value, height }
}
function moveDivider(event: PointerEvent) {
  if (dragStart) setSplit(dragStart.split + (event.clientY - dragStart.y) / dragStart.height * 100)
}
function endDrag() { dragStart = undefined }
function resizeKey(event: KeyboardEvent) {
  const changes: Record<string, number> = { ArrowUp: split.value - 4, ArrowDown: split.value + 4, Home: 19, End: 70 }
  if (!(event.key in changes)) return
  event.preventDefault()
  setSplit(changes[event.key])
}

function projectLetter(project: Project) {
  return [...project.name][0]?.toUpperCase() || 'P'
}
</script>

<template>
  <div v-if="!state.ready" class="splash" aria-label="Steve loading" data-testid="splash">
    <div class="splash-brand">
      <img :src="hat" alt="" class="splash-hat" />
      <span class="wordmark">Steve</span>
      <p>Your Dev Babysitter</p>
      <div class="splash-progress" aria-hidden="true"><span></span></div>
      <span class="splash-label" role="status">Preparing your workspace…</span>
    </div>
  </div>
  <div v-else class="window" :class="{ 'cerebro-mode': cerebro }">
    <header class="masthead">
      <div class="masthead-art" aria-hidden="true"></div>
      <div class="brand">
        <img :src="hat" alt="" class="brand-hat" />
        <span class="brand-rule" aria-hidden="true"></span>
        <h1 class="wordmark">Steve</h1>
        <p>Your Dev Babysitter</p>
      </div>
      <div class="mode-switch" role="group" aria-label="Display mode">
        <button type="button" :aria-pressed="!cerebro" @click="setMode('normal')">Normal</button>
        <button type="button" :aria-pressed="cerebro" @click="setMode('cerebro')"><Radio :size="14" aria-hidden="true" /> Cerebro</button>
      </div>
    </header>

    <main ref="layout" class="workspace" :class="{ focused }" :style="{ '--split': split + '%' }">
      <section class="repo-panel" aria-labelledby="repos-title">
        <div class="repo-toolbar">
          <div class="repo-heading">
            <Layers3 :size="25" aria-hidden="true" />
            <h2 id="repos-title">{{ cerebro ? 'Vessels' : 'Repositories' }}</h2>
            <span class="repo-count" :aria-label="state.projects.length + ' registered projects'">{{ state.projects.length }}</span>
          </div>
          <label class="search-field">
            <Search :size="17" aria-hidden="true" /><span class="sr-only">Search repositories</span>
            <input v-model="query" type="search" placeholder="Search repositories…" autocomplete="off" />
          </label>
          <button id="add-repo-button" type="button" class="button primary add-button" @click="openEditor()"><Plus :size="20" /> <span>Add Repo</span></button>
        </div>

        <div ref="repoScroll" class="repo-scroll" data-testid="repo-scroll" @scroll="onRepoScroll">
          <ul v-if="filtered.length" class="repo-list">
            <li v-for="project in filtered" :id="'repo-' + project.id" :key="project.id" class="repo-row"
              :class="{ selected: selectedId === project.id, 'repo-drop-target': repoDrag?.target === project.id && repoDrag.id !== project.id }"
              :aria-label="project.name" :data-status="project.status" :data-repo-id="project.id">
              <div class="repo-leading">
                <button type="button" class="repo-grip" :aria-label="'Reorder ' + project.name"
                  aria-keyshortcuts="ArrowUp ArrowDown" :aria-disabled="!canReorder"
                  :title="query.trim() ? 'Clear the search to reorder' : 'Drag to reorder, or use the Up and Down arrow keys'"
                  @pointerdown="beginRepoDrag(project.id, $event)" @pointermove="moveRepoDrag" @pointerup="releaseRepoDrag"
                  @lostpointercapture="repoDrag = undefined" @keydown="moveRepoKey(project.id, $event)">
                  <GripVertical :size="16" aria-hidden="true" />
                </button>
              <button type="button" class="repo-identity" :aria-pressed="selectedId === project.id"
                :aria-label="'View console for ' + project.name" @click="selectedId = project.id">
                <span class="repo-avatar" :class="'avatar-' + project.id">
                  <CalendarDays v-if="project.id === 'kintai'" :size="22" aria-hidden="true" />
                  <span v-else>{{ projectLetter(project) }}</span>
                </span>
                <span class="repo-text">
                  <strong :title="project.name">{{ project.name }}</strong>
                  <small :title="project.folder">{{ project.folder }}</small>
                </span>
              </button>
              </div>
              <div class="repo-state">
                <StatusChip :status="displayStatus(project)" :cerebro="cerebro" />
                <small v-if="project.available === false" title="Edit the registration to select its new location.">Folder missing</small>
                <small v-else-if="project.portState === 'inUse' && isActive(project.status)">Port in use</small>
                <small v-else-if="project.httpState === 'unavailable'">HTTP unavailable</small>
                <small v-else-if="project.detail" :title="project.detail">{{ project.detail }}</small>
                <small v-else-if="project.portState === 'unknown' && !isActive(project.status)">Port status unknown</small>
              </div>
              <div class="repo-url">
                <button v-if="project.status === 'running'" type="button" class="url-link" aria-label="Open local URL" :disabled="!canOpen(project)"
                  :title="'Open ' + displayedUrl(project) + (project.actualUrl && project.actualUrl !== project.url ? ' · Configured: ' + project.url : '')" @click="service.open(project.id)">
                  <ArrowUpRight :size="16" aria-hidden="true" /><span>{{ displayedUrl(project) }}</span>
                </button>
                <span v-else class="idle-url" :title="project.url"><ArrowUpRight :size="16" aria-hidden="true" /><span>{{ project.url }}</span></span>
              </div>
              <div class="row-actions">
                <button v-if="project.status === 'running'" type="button" class="button run-button" @click="stop(project)"><Square :size="12" fill="currentColor" /> Stop</button>
                <button v-else-if="project.status === 'starting'" type="button" class="button outline run-button cancel-button" @click="stop(project)"><X :size="15" /> Cancel</button>
                <button v-else-if="project.status === 'stopping'" type="button" class="button run-button" disabled><Square :size="12" fill="currentColor" /> Stop</button>
                <button v-else type="button" class="button run-button" :disabled="project.available === false || project.portState === 'inUse'" @click="start(project)"><Play :size="13" fill="currentColor" /> {{ project.status === 'error' ? 'Retry' : 'Babysit' }}</button>
                <button type="button" class="icon-button more-button" :aria-label="'Actions for ' + project.name"
                  :aria-expanded="menu?.id === project.id" @click="openMenu(project, $event)">
                  <MoreHorizontal :size="20" />
                </button>
              </div>
            </li>
          </ul>
          <div v-else class="empty-list">
            <FolderOpen :size="24" aria-hidden="true" />
            <strong>{{ query ? 'No matches' : 'No repositories yet' }}</strong>
            <span>{{ query ? 'Try a project name or folder path.' : 'Add a project folder to get started.' }}</span>
          </div>
        </div>
      </section>

      <div v-if="!focused" class="splitter" role="separator" aria-orientation="horizontal" aria-label="Resize repository list and Console"
        :aria-valuenow="Math.round(split)" :aria-valuemin="19" :aria-valuemax="70" tabindex="0"
        @pointerdown="dragDivider" @pointermove="moveDivider" @lostpointercapture="endDrag"
        @pointerup="endDrag" @pointercancel="endDrag" @keydown="resizeKey">
        <GripHorizontal :size="25" aria-hidden="true" />
      </div>

      <ConsolePanel :project="selected" :focused="focused" :cerebro="cerebro"
        @focus="focused = !focused" @clear="selected && service.clearLogs(selected.id)"
        @open="selected && service.open(selected.id)" @notify="notify" />
    </main>

    <footer class="statusbar">
      <span><span class="footer-dot" :class="{ live: runningCount > 0 }"></span>{{ runningCount }} running</span>
      <span>{{ service.native ? '1.0.0' : 'Mock prototype' }}</span>
    </footer>

    <Teleport to="body">
      <template v-if="menu && menuProject">
        <div class="menu-dismiss" aria-hidden="true" @click="closeMenu()"></div>
        <div ref="menuPanel" class="action-menu" role="group" :aria-label="'Repository actions for ' + menuProject.name"
          :style="{ left: menu.left + 'px', top: menu.top + 'px', transform: menu.above ? 'translateY(-100%)' : '' }">
          <button v-if="isActive(menuProject.status)" type="button"
            :disabled="menuProject.status !== 'running' || menuProject.available === false" @click="start(menuProject, true)"><RotateCw :size="16" /> Restart</button>
          <button type="button" @click="terminal(menuProject)"><Terminal :size="16" /> Open in Terminal</button>
          <button type="button" :disabled="menuProject.available === false" @click="service.openInEditor(menuProject.id); closeMenu(true)"><Code :size="16" /> Open in Editor</button>
          <button v-if="menuProject.status === 'running'" type="button" :disabled="!canOpen(menuProject)" @click="service.open(menuProject.id); closeMenu(true)"><ExternalLink :size="16" /> Open in Browser</button>
          <button type="button" :disabled="isActive(menuProject.status)" @click="openEditor(menuProject)"><Pencil :size="16" /> Edit Repo</button>
          <button type="button" class="remove-action" :disabled="isActive(menuProject.status)" @click="askRemove(menuProject)"><Trash2 :size="16" /> Remove Repo</button>
        </div>
      </template>
      <RepoDialog v-if="editor" :service="service" :project="editor.project" :dropped="editor.folder" @dismiss="finishEditor()" @saved="finishEditor" />
      <dialog v-if="confirmLaunch" ref="launchDialog" class="modal" aria-labelledby="launch-title" @cancel.prevent="dismissLaunch">
        <div class="modal-head">
          <span class="modal-symbol"><RotateCw v-if="restartLaunch" :size="19" /><Play v-else :size="19" /></span><h2 id="launch-title">{{ restartLaunch ? 'Restart' : 'Babysit' }} {{ confirmLaunch.name }}?</h2>
          <button type="button" class="icon-button dialog-close" aria-label="Close dialog" :disabled="launching" @click="dismissLaunch"><X :size="19" /></button>
        </div>
        <div class="modal-body">
          <dl class="launch-summary">
            <dt>Folder</dt><dd>{{ confirmLaunch.folder }}</dd>
            <dt>Startup command</dt><dd>{{ confirmLaunch.command }}</dd>
            <dt>Configured local URL</dt><dd>{{ confirmLaunch.url }}</dd>
            <dt>Startup timeout</dt><dd>{{ confirmLaunch.startupTimeoutSeconds ?? 30 }} s</dd>
          </dl>
          <p class="launch-warning">Start only projects you trust. Development tools may write caches and generated files to the project folder.</p>
        </div>
        <div class="modal-foot">
          <button type="button" class="button outline" autofocus :disabled="launching" @click="dismissLaunch">Cancel</button>
          <button type="button" class="button primary" :disabled="launching" @click="executeLaunch">{{ restartLaunch ? 'Restart' : 'Run Babysit' }}</button>
        </div>
      </dialog>
      <dialog v-if="confirmRemove" ref="removeDialog" class="modal remove-modal" aria-labelledby="remove-title" @cancel.prevent="cancelRemove">
        <div class="modal-head"><span class="modal-symbol"><Trash2 :size="21" /></span><h2 id="remove-title">Remove Repo</h2><button type="button" class="icon-button dialog-close" aria-label="Close dialog" @click="cancelRemove"><X :size="19" /></button></div>
        <div class="modal-body"><p>Remove <strong>{{ confirmRemove.name }}</strong> from Steve? Its folder and files stay on disk.</p></div>
        <div class="modal-foot"><button type="button" class="button outline" autofocus @click="cancelRemove">Cancel</button><button type="button" class="button primary" @click="remove">Remove</button></div>
      </dialog>
    </Teleport>

    <Transition name="notice">
      <div v-if="notice" class="toast" :class="{ 'toast-error': notice.error }" role="status">
        <span class="toast-icon"><AlertCircle v-if="notice.error" :size="18" /><Check v-else :size="18" /></span>
        <span class="toast-text"><strong>{{ notice.title }}</strong><small>{{ notice.detail }}</small></span>
        <button type="button" class="icon-button" aria-label="Dismiss notification" @click="notice = undefined"><X :size="16" /></button>
      </div>
    </Transition>
  </div>
</template>
