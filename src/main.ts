import { createApp } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import App from './App.vue'
import { createMockService, readMockOptions } from './mock'
import './styles.css'

async function bootstrap() {
  const useNative = isTauri() && new URLSearchParams(location.search).get('backend') !== 'mock'
  const service = useNative ? new (await import('./native')).NativeService() : createMockService(readMockOptions(location.search))
  createApp(App, { service }).mount('#app')
}

void bootstrap()
