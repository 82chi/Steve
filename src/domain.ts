export type Status = 'stopped' | 'starting' | 'running' | 'stopping' | 'error'
export type PortState = 'unknown' | 'free' | 'inUse' | 'managed'
export type DisplayStatus = Status | 'conflict'
export type LogSource = 'stdout' | 'stderr' | 'steve'

export interface Analysis {
  framework?: string | null
  language?: string | null
  styling?: string | null
  packageManager?: string | null
  recommendedUrl?: string | null
  scripts: Array<{ name: string; body: string; command?: string }>
  warnings: string[]
}

export interface RepoDraft {
  analysis?: Analysis | null
  startupTimeoutSeconds?: number | null
  name: string
  folder: string
  command: string
  url: string
}

export interface FolderChoice extends RepoDraft {
  kind: string
}

export interface LogEntry {
  id: number
  time: string
  source: LogSource
  text: string
  tone?: 'command' | 'success' | 'warning' | 'error'
}

export interface Project extends RepoDraft {
  id: string
  status: Status
  portState: PortState
  runId: number
  detail: string
  browserFailed?: boolean
  processAlive?: boolean
  httpState?: 'idle' | 'waiting' | 'ready' | 'unavailable'
  browserState?: 'notRequested' | 'requested' | 'failed'
  actualUrl?: string | null
  available?: boolean
  logs: readonly LogEntry[]
}

export interface Notice {
  id: number
  title: string
  detail: string
  tone?: 'error'
}

export interface Snapshot {
  revision?: number
  ready: boolean
  projects: readonly Project[]
  notice?: Notice | null
}

export interface SteveService {
  readonly native?: boolean
  pickFolder?(): Promise<FolderChoice | undefined>
  onFolder?(listener: (folder: FolderChoice) => void): () => void
  subscribe(listener: (state: Snapshot) => void): () => void
  initialize(): Promise<void>
  folderChoices: readonly FolderChoice[]
  inspectFolder(name: string): FolderChoice
  save(draft: RepoDraft, id?: string): Promise<string>
  remove(id: string): Promise<void>
  reorder(id: string, target: string): Promise<void>
  start(id: string, confirmed?: Project): void | Promise<void>
  restart(project: Project): void | Promise<void>
  stop(id: string): void
  open(id: string): void
  openTerminal(id: string): void
  openInEditor(id: string): void
  clearLogs(id: string): void
}

export function displayedUrl(project: Project) {
  return project.status === 'running' ? project.actualUrl || project.url : project.url
}

const normalNames: Record<DisplayStatus, string> = {
  stopped: 'Stopped', starting: 'Starting', running: 'Running',
  stopping: 'Stopping', error: 'Error', conflict: 'Port in use',
}

const cerebroNames: Record<DisplayStatus, string> = {
  stopped: 'Sealed', starting: 'Opening the Gate...', running: 'Upside Down',
  stopping: 'Sealing the Gate...', error: 'Code Red', conflict: 'Port in use',
}

export function statusLabel(status: DisplayStatus, cerebro: boolean) {
  return (cerebro ? cerebroNames : normalNames)[status]
}

export function displayStatus(project: Project): DisplayStatus {
  return project.portState === 'inUse' && !isActive(project.status) ? 'conflict' : project.status
}

export function portDetail(project: Project) {
  if (project.portState === 'inUse') return 'Port already in use at ' + project.url + '.'
  if (project.portState === 'unknown' && !isActive(project.status)) return 'Port use could not be verified.'
  return ''
}

export function canOpen(project: Project) {
  return project.status === 'running' && project.portState === 'managed' && project.httpState === 'ready'
}

export function browserLaunchFailed(project: Project) {
  return project.status === 'running' && (project.browserState === 'failed' || project.browserFailed === true)
}

export function isActive(status: Status) {
  return status === 'starting' || status === 'running' || status === 'stopping'
}
