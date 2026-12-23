<script setup lang="ts">
import { nextTick, onMounted, reactive, ref, watch } from 'vue'
import { ChevronRight, FileCode2, Folder, FolderInput, FolderOpen, X } from '@lucide/vue'
import type { FolderChoice, Project, RepoDraft, SteveService } from './domain'

const props = defineProps<{ service: SteveService; project?: Project; dropped?: FolderChoice }>()
const emit = defineEmits<{ dismiss: []; saved: [id: string] }>()
const draft = reactive<RepoDraft>(props.project
  ? { name: props.project.name, folder: props.project.folder, command: props.project.command, url: props.project.url, analysis: props.project.analysis ? JSON.parse(JSON.stringify(props.project.analysis)) : undefined }
  : { name: '', folder: '', command: '', url: '' })
const dialog = ref<HTMLDialogElement>()
const firstChoice = ref<HTMLButtonElement>()
const folderButton = ref<HTMLButtonElement>()
const showChoices = ref(false)
const dragging = ref(false)
const saving = ref(false)
const error = ref('')
const kind = ref('')
const startupTimeout = ref<number | string>(props.project?.startupTimeoutSeconds ?? 30)

onMounted(() => dialog.value?.showModal())
watch(() => props.dropped, folder => { if (folder) choose(folder) }, { immediate: true })

async function selectFolder() {
  if (!props.service.pickFolder) { await toggleChoices(); return }
  try {
    const folder = await props.service.pickFolder()
    if (folder) choose(folder)
  } catch (failure) { error.value = String(failure) }
}

async function toggleChoices() {
  showChoices.value = !showChoices.value
  await nextTick()
  if (showChoices.value) firstChoice.value?.focus()
  else folderButton.value?.focus()
}

function choose(choice: FolderChoice) {
  Object.assign(draft, { name: choice.name, folder: choice.folder, command: choice.command, url: choice.url, analysis: choice.analysis })
  kind.value = choice.kind
  error.value = ''
  showChoices.value = false
  folderButton.value?.focus()
}

function drop(event: DragEvent) {
  dragging.value = false
  if (props.service.native) return
  const data = event.dataTransfer
  const preset = data?.getData('application/x-steve-sample')
  const choice = props.service.folderChoices.find(item => item.folder === preset)
  if (choice) { choose(choice); return }
  const entry = data?.items[0]?.webkitGetAsEntry?.()
  if (entry?.isDirectory) { choose(props.service.inspectFolder(entry.name)); return }
  error.value = 'Drop a folder or select a sample below.'
}

async function save() {
  if (saving.value) return
  const seconds = Number(startupTimeout.value)
  if (props.service.native && (!Number.isInteger(seconds) || seconds < 1 || seconds > 600)) {
    error.value = 'Startup timeout must be between 1 and 600 seconds.'
    return
  }
  saving.value = true
  try {
    emit('saved', await props.service.save({ ...draft, ...(props.service.native ? { startupTimeoutSeconds: seconds } : {}) }, props.project?.id))
  } catch (failure) {
    error.value = failure instanceof Error ? failure.message : String(failure)
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <dialog ref="dialog" class="modal" aria-labelledby="repo-title" @cancel.prevent="emit('dismiss')">
    <div class="modal-head">
      <span class="modal-symbol"><Folder :size="23" aria-hidden="true" /></span>
      <h2 id="repo-title">{{ project ? 'Edit Repo' : 'Add Repo' }}</h2>
      <button type="button" class="icon-button dialog-close" aria-label="Close dialog" @click="emit('dismiss')"><X :size="19" /></button>
    </div>
    <form novalidate @submit.prevent="save">
      <div class="modal-body">
        <div class="drop-zone" :class="{ dragging }" @dragover.prevent="dragging = true"
          @dragleave.self="dragging = false" @drop.prevent="drop">
          <FolderInput :size="30" aria-hidden="true" />
          <strong>{{ draft.folder || 'Drop a project folder here' }}</strong>
          <span v-if="!draft.folder">{{ service.native ? 'Or choose a folder with the Windows dialog.' : 'Or choose a sample project for this mock.' }}</span>
          <span v-else-if="kind">{{ kind }} · {{ service.native ? 'selected for analysis' : 'fields filled from sample' }}</span>
          <button ref="folderButton" type="button" class="button outline sample-select"
            :aria-expanded="showChoices" @click="selectFolder">
            <FolderOpen :size="16" /> {{ draft.folder ? 'Change Folder' : 'Select Folder' }}
          </button>
        </div>
        <div v-if="showChoices" class="sample-picker" aria-label="Sample folders">
          <button v-for="(choice, index) in service.folderChoices" :key="choice.folder"
            :ref="index === 0 ? (el) => { firstChoice = el as HTMLButtonElement } : undefined"
            type="button" class="sample-option" draggable="true"
            @dragstart="(event) => event.dataTransfer?.setData('application/x-steve-sample', choice.folder)"
            @click="choose(choice)">
            <FileCode2 :size="18" aria-hidden="true" />
            <span><strong>{{ choice.name }}</strong><small>{{ choice.folder }}</small></span>
            <span class="sample-kind">{{ choice.kind }}</span><ChevronRight :size="16" aria-hidden="true" />
          </button>
        </div>
        <div class="repo-fields">
          <label class="field span"><span>Display name</span><input v-model="draft.name" placeholder="e.g. Weekly Share" autocomplete="off" maxlength="80" /></label>
          <label class="field"><span>Startup command</span><input v-model="draft.command" placeholder="npm run dev" autocomplete="off" maxlength="240" /></label>
          <label class="field"><span>Local URL</span><input v-model="draft.url" type="url" placeholder="http://localhost:5173" autocomplete="off" maxlength="400" /></label>
        </div>
        <label v-if="service.native" class="field analysis-details">
          <span>Startup timeout (seconds)</span>
          <input v-model="startupTimeout" type="number" min="1" max="600" step="1" />
        </label>
        <details v-if="service.native && draft.analysis" class="analysis-details" open>
          <summary>Project analysis</summary>
          <div class="repo-fields">
            <label class="field"><span>Framework</span><input v-model="draft.analysis.framework" placeholder="Unknown" /></label>
            <label class="field"><span>Language</span><input v-model="draft.analysis.language" placeholder="Unknown" /></label>
            <label class="field"><span>Styling</span><input v-model="draft.analysis.styling" placeholder="Unknown" /></label>
            <label class="field"><span>Package manager</span><input v-model="draft.analysis.packageManager" placeholder="Unknown" /></label>
          </div>
          <p>Recommended URL: {{ draft.analysis.recommendedUrl ?? 'Unknown' }}</p>
          <label v-if="draft.analysis.scripts.length" class="field">
            <span>Available scripts</span>
            <select @change="(event) => {
              const name = (event.target as HTMLSelectElement).value
              const script = draft.analysis?.scripts.find(item => item.name === name)
              if (script?.command) draft.command = script.command
              else if (name && draft.analysis?.packageManager?.trim()) draft.command = draft.analysis.packageManager.trim() + ' run ' + name
            }">
              <option value="">Use a detected startup script…</option>
              <option v-for="script in draft.analysis.scripts" :key="script.name" :value="script.name">{{ script.name }} · {{ script.body }}</option>
            </select>
          </label>
          <p v-for="warning in draft.analysis.warnings" :key="warning">{{ warning }}</p>
        </details>
        <p v-if="error" class="form-error" role="alert">{{ error }}</p>
      </div>
      <div class="modal-foot">
        <button type="button" class="button outline" @click="emit('dismiss')">Cancel</button>
        <button type="submit" class="button primary" :disabled="saving">{{ project ? 'Save changes' : 'Add project' }}</button>
      </div>
    </form>
  </dialog>
</template>
