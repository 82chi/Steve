import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { FolderChoice, Project, RepoDraft, Snapshot, SteveService } from './domain'

export class NativeService implements SteveService {
  readonly native = true
  readonly folderChoices = []
  private value: Snapshot = { ready: false, projects: [] }
  private callbacks = new Set<(value: Snapshot) => void>()
  private dropped = new Set<(value: FolderChoice) => void>()
  private revision = -1
  private backendNotice = 0
  private localNotice = 0

  subscribe(listener: (value: Snapshot) => void) {
    this.callbacks.add(listener)
    listener(this.value)
    return () => { this.callbacks.delete(listener) }
  }

  onFolder(listener: (value: FolderChoice) => void) {
    this.dropped.add(listener)
    return () => { this.dropped.delete(listener) }
  }

  async initialize() {
    try {
      await listen<Snapshot>('steve:snapshot', event => this.apply(event.payload))
      await listen<RepoDraft>('steve:folder', event => {
        const folder = { ...event.payload, kind: 'Windows folder' }
        this.dropped.forEach(listener => listener(folder))
      })
      const refresh = async () => this.apply(await invoke<Snapshot>('steve_snapshot'))
      await refresh()
      window.setInterval(() => { void refresh().catch(() => {}) }, 3000)
    } catch (error) {
      this.value = { ...this.value, ready: true }
      this.report('Windows backend unavailable', error)
    }
  }

  private apply(value: Snapshot) {
    const revision = value.revision ?? 0
    if (revision <= this.revision) return
    this.revision = revision
    const hasNotice = value.notice && value.notice.id > this.backendNotice
    if (hasNotice) this.backendNotice = value.notice!.id
    this.value = { ...value, notice: hasNotice ? value.notice : this.value.notice }
    this.publish()
  }

  private publish() { this.callbacks.forEach(listener => listener(this.value)) }

  private report(title: string, error: unknown) {
    this.value = {
      ...this.value, notice: { id: --this.localNotice, title, detail: String(error), tone: 'error' },
    }
    this.publish()
  }

  inspectFolder(): FolderChoice { throw new Error('Choose a folder with the Windows dialog or Explorer.') }
  async pickFolder(): Promise<FolderChoice | undefined> {
    const folder = await invoke<RepoDraft | null>('steve_pick')
    return folder ? { ...folder, kind: 'Windows folder' } : undefined
  }

  save(draft: RepoDraft, id?: string) { return invoke<string>('steve_save', { draft, id }) }
  remove(id: string) { return invoke<void>('steve_remove', { id }) }
  reorder(id: string, target: string) { return invoke<void>('steve_reorder', { id, target }) }
  start(id: string, project?: Project) {
    if (!project) return Promise.reject('Review the startup command first.')
    return invoke<void>('steve_start', { id, command: project.command, folder: project.folder })
  }

  restart(project: Project) {
    const { id, runId, command, folder } = project
    return invoke<void>('steve_restart', { id, runId, command, folder })
  }

  stop(id: string) { this.action('steve_stop', id, 'Could not stop project') }
  open(id: string) { this.action('steve_open', id, 'Could not open URL') }
  openTerminal(id: string) { this.action('steve_terminal', id, 'Could not open terminal') }
  openInEditor(id: string) { this.action('steve_editor', id, 'Could not open editor') }
  clearLogs(id: string) { this.action('steve_clear', id, 'Could not clear logs') }
  private action(command: string, id: string, title: string) {
    void invoke(command, { id }).catch(error => this.report(title, error))
  }
}
