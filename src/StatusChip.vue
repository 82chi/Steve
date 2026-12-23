<script setup lang="ts">
import { AlertCircle, LoaderCircle } from '@lucide/vue'
import { statusLabel } from './domain'
import type { DisplayStatus } from './domain'

defineProps<{ status: DisplayStatus; cerebro: boolean }>()
</script>

<template>
  <span class="status-chip" :class="'status-' + status" data-testid="status">
    <LoaderCircle v-if="status === 'starting' || status === 'stopping'" class="spin" :size="13" aria-hidden="true" />
    <AlertCircle v-else-if="status === 'error' || status === 'conflict'" :size="13" aria-hidden="true" />
    <span v-else class="status-dot" aria-hidden="true"></span>
    {{ statusLabel(status, cerebro) }}
  </span>
</template>
