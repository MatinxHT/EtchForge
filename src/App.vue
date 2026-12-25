<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { Channel, invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import {
  ArrowRight,
  Check,
  ChevronDown,
  CircleCheck,
  CircleAlert,
  Copy,
  FilePlus2,
  Folder,
  FolderOpen,
  HardDrive,
  Info,
  LoaderCircle,
  Settings2,
  ShieldCheck,
  X,
} from '@lucide/vue'
import { labels } from './labels'
import type { Startup, ImageInfo, Result } from './types'

const config = ref<Startup>({ version: '', language: 'zh', qemu: '', formats: [] })
const t = (key: keyof typeof labels) => labels[key][config.value.language === 'zh' ? 0 : 1]
const image = ref<ImageInfo>()
const format = ref('esxi')
const current = computed(() => config.value.formats.find((f) => f.id === format.value))
const folder = ref('')
const progress = ref(0)
const error = ref('')
const task = ref<'' | 'busy' | 'running' | 'folder'>('')
const canceled = ref(false)
const result = ref<Result>()
const elapsed = ref('')
const dialog = ref<HTMLDialogElement>()
const panel = ref<'detail' | 'settings'>('settings')
const expected = ref('')
const copied = ref('')
const optical = computed(() => image.value?.format === 'iso')
const supported = computed(
  () => !!config.value.qemu || (format.value === 'esxi' && image.value?.format === 'raw'),
)
const hashKeys = ['sha256', 'md5'] as const
let unlisten: UnlistenFn | undefined
let sequence = 0

const names = computed(() => {
  if (result.value) return result.value.files.map((s) => s.split(/[\\/]/).pop())
  if (!image.value || !current.value || optical.value) return []
  const stem = image.value.name.replace(/\.[^.]+$/, '') + '-' + format.value
  const paths = [stem + '.' + current.value.extension]
  if (format.value === 'esxi' || format.value === 'vmdk-flat') paths.push(stem + '-flat.vmdk')
  if (format.value === 'vmdk-split') paths.push(stem + '-s001.vmdk …')
  return paths
})
const status = computed(() => {
  if (task.value && task.value !== 'folder') return t(task.value) + ' · ' + progress.value + '%'
  if (canceled.value) return t('canceled')
  if (result.value) return t('done')
  if (optical.value) return t('optical')
  if (!config.value.qemu && !supported.value) return t('fallback')
  return image.value ? t('ready') : t('wait')
})
function bytes(value: string | null) {
  if (!value) return '—'
  const n = Number(value)
  const i = Math.min(5, Math.max(0, Math.floor(Math.log2(n || 1) / 10)))
  return (
    (n / 1024 ** i).toLocaleString(undefined, { maximumFractionDigits: 2 }) +
    ' ' +
    ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'][i]
  )
}
function reset() {
  result.value = undefined
  canceled.value = false
  error.value = ''
  progress.value = 0
}
async function run(kind: 'busy' | 'running' | 'folder', dropped = false) {
  if (task.value) return
  task.value = kind
  error.value = ''
  progress.value = 0
  const id = ++sequence
  const channel = new Channel<number>()
  channel.onmessage = (n) => {
    if (id === sequence && task.value) progress.value = n
  }
  try {
    if (kind === 'busy') {
      const data = await invoke<{ image: ImageInfo; folder: string } | null>('import_image', {
        dropped,
        progress: channel,
      })
      if (data) {
        reset()
        image.value = data.image
        folder.value = data.folder
        expected.value = ''
      }
    } else if (kind === 'folder') {
      const value = await invoke<string | null>('choose_folder')
      if (value) {
        reset()
        folder.value = value
      }
    } else {
      reset()
      const start = performance.now()
      result.value = await invoke<Result>('convert_image', {
        format: format.value,
        progress: channel,
      })
      elapsed.value = ((performance.now() - start) / 1000).toFixed(1) + ' s'
    }
  } catch (e) {
    if (String(e) === 'cancelled') canceled.value = true
    else error.value = String(e)
  } finally {
    task.value = ''
  }
}
async function command(name: string, args?: Record<string, unknown>) {
  try {
    await invoke(name, args)
  } catch (e) {
    error.value = String(e)
  }
}
async function copy(key: (typeof hashKeys)[number]) {
  if (!image.value) return
  try {
    await navigator.clipboard.writeText(image.value[key])
    copied.value = key
    setTimeout(() => {
      copied.value = ''
    }, 1500)
  } catch (e) {
    error.value = String(e)
  }
}
function show(type: typeof panel.value) {
  panel.value = type
  dialog.value?.showModal()
}
onMounted(async () => {
  try {
    config.value = await invoke<Startup>('startup')
    unlisten = await listen('image-dropped', () => {
      if (!dialog.value?.open) run('busy', true)
    })
  } catch (e) {
    error.value = String(e)
  }
})
onUnmounted(() => unlisten?.())
</script>

<template>
  <header>
    <img src="../Assets/etchforge.png" alt="" width="38" height="38" />
    <strong>EtchForge</strong><small v-if="config.version">v{{ config.version }}</small>
    <div class="spacer"></div>
    <span class="engine" :class="{ unavailable: !config.qemu }"
      ><i></i>{{ config.qemu.replace('qemu-img version ', 'QEMU ') || t('offline') }}</span
    >
    <button
      class="icon"
      :aria-label="t('settings')"
      :title="t('settings')"
      @click="show('settings')"
    >
      <Settings2 />
    </button>
  </header>
  <main>
    <div class="grid">
      <section>
        <h2>
          <b>01</b>{{ t('source') }}<span class="spacer"></span>
          <button v-if="image" class="text" :disabled="!!task" @click="run('busy')">
            {{ t('replace') }}
          </button>
        </h2>
        <button v-if="!image" class="drop" :disabled="!!task" @click="run('busy')">
          <span class="disk"
            ><HardDrive :size="42" :stroke-width="1.55" /><ArrowRight :size="20"
          /></span>
          <strong>{{ t('drop') }}</strong>
          <span class="extensions">RAW · VMDK · VHD(X) · QCOW2 · VDI · DMG · ISO</span>
          <span class="pick"><FilePlus2 :size="16" />{{ t('select') }}</span>
        </button>
        <template v-else>
          <div class="file">
            <HardDrive :size="24" /><strong :title="image.path">{{ image.name }}</strong>
            <span class="badge">{{ image.format.toUpperCase() }}</span>
          </div>
          <div class="stats">
            <div>
              <label>{{ t('size') }}</label>{{ bytes(image.bytes) }}
            </div>
            <div>
              <label>{{ t('capacity') }}</label>{{ bytes(image.virtualBytes) }}
            </div>
            <div>
              <label>{{ t('layout') }}</label>{{ image.layout.scheme }}
              <CircleAlert v-if="image.layout.issues.length" color="#bd641f" :size="14" />
            </div>
          </div>
          <div v-for="key in hashKeys" :key="key" class="hash">
            <label>{{ key === 'sha256' ? 'SHA-256' : 'MD5' }}</label>
            <div>
              <code>{{ image[key] }}</code><button
                class="icon"
                :title="t('copy')"
                @click="copy(key)"
              >
                <Check v-if="copied === key" :aria-label="t('copied')" /><Copy v-else />
              </button>
            </div>
          </div>
          <button class="text details" @click="show('detail')">
            <Info :size="16" />{{ t('detail') }}
          </button>
        </template>
      </section>
      <section>
        <h2><b>02</b>{{ t('target') }}</h2>
        <label for="format">{{ t('format') }}</label>
        <div class="select">
          <select id="format" v-model="format" :disabled="!!task || optical" @change="reset">
            <option
              v-for="f in config.formats"
              :key="f.id"
              :value="f.id"
              :disabled="!config.qemu && f.id !== 'esxi'"
            >
              {{ f.name }}
            </option>
          </select>
          <ChevronDown :size="17" />
        </div>
        <p class="description">{{ t(format as keyof typeof labels) }}</p>
        <label>{{ t('directory') }}</label>
        <button class="folder" :disabled="!!task" @click="run('folder')">
          <Folder :size="18" /><span :title="folder">{{ folder || t('auto') }}</span
          ><em>{{ t('choose') }}</em>
        </button>
        <div class="preview">
          <label>{{ t('output') }}</label>
          <div v-if="!names.length" class="muted">—</div>
          <code v-for="n in names" :key="n" :title="n">{{ n }}</code>
        </div>
      </section>
    </div>
    <div v-if="error" role="alert">
      <CircleAlert :size="17" /><span>{{ error }}</span
      ><button class="icon" @click="error = ''"><X /></button>
    </div>
    <footer>
      <div class="meter" v-if="task && task !== 'folder'" :style="{ width: progress + '%' }"></div>
      <div class="status" aria-live="polite">
        <LoaderCircle v-if="task" class="spin" /><CircleCheck
          v-else-if="result"
          class="success"
        /><i v-else></i>
        <div>
          <strong>{{ status }}</strong>
          <p v-if="result">
            {{ result.files.length }} {{ t('files') }} · {{ bytes(result.bytes) }} · {{ elapsed }}
          </p>
          <p v-else><ShieldCheck :size="14" />{{ t('safe') }}</p>
        </div>
      </div>
      <button v-if="task && task !== 'folder'" class="action secondary" @click="command('cancel')">
        {{ t('cancel') }}
      </button>
      <button v-else-if="result" class="action" @click="command('open_output')">
        <FolderOpen :size="18" />{{ t('open') }}
      </button>
      <button
        v-else
        class="action"
        :disabled="!!task || !image || !supported || optical"
        @click="run('running')"
      >
        {{ t('action') }}<ArrowRight :size="18" />
      </button>
    </footer>
  </main>
  <dialog ref="dialog" :class="panel">
    <div class="dialog-title">
      <h2>{{ t(panel) }}</h2>
      <button class="icon" @click="dialog?.close()" :aria-label="t('close')"><X /></button>
    </div>
    <template v-if="panel === 'settings'">
      <label for="language">{{ t('language') }}</label>
      <select
        id="language"
        v-model="config.language"
        @change="command('set_language', { language: config.language })"
      >
        <option value="zh">简体中文</option>
        <option value="en">English</option>
      </select>
      <p>{{ t('builtin') }} · {{ config.qemu || t('offline') }}</p>
    </template>
    <template v-else-if="image">
      <code>{{ image.path }}</code>
      <p>
        {{ t('capacity') }} · {{ image.virtualBytes }} B　 {{ t('allocated') }} ·
        {{ bytes(image.allocated) }}　 {{ t('sector') }} · {{ image.layout.sector }} B
      </p>
      <p v-if="image.backing">{{ t('backing') }} · {{ image.backing }}</p>
      <p v-if="image.layout.issues.length" class="warning">{{ image.layout.issues.join(' · ') }}</p>
      <p v-else-if="['GPT', 'MBR'].includes(image.layout.scheme)" class="success">
        {{ image.layout.scheme }} · {{ t('health') }}
      </p>
      <table v-if="image.layout.partitions.length">
        <thead>
          <tr>
            <th>#</th>
            <th>{{ t('volume') }}</th>
            <th>{{ t('start') }}</th>
            <th>{{ t('capacity') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="p in image.layout.partitions" :key="p.number">
            <td>{{ p.number }}</td>
            <td>
              {{ p.kind }} · {{ p.filesystem }} {{ p.label }}
              {{ p.bootable ? ' · ' + t('boot') : '' }}
            </td>
            <td>{{ p.start }}</td>
            <td>{{ bytes(p.size) }}</td>
          </tr>
        </tbody>
      </table>
      <details v-if="image.details">
        <summary>{{ image.format.toUpperCase() }}</summary>
        <pre>{{ image.details }}</pre>
      </details>
      <label for="expected">{{ t('verify') }}</label>
      <input id="expected" v-model.trim="expected" :placeholder="t('paste')" spellcheck="false" />
      <p v-if="expected" :class="expected.toLowerCase() === image.sha256 ? 'success' : 'warning'">
        {{ t(expected.toLowerCase() === image.sha256 ? 'match' : 'mismatch') }}
      </p>
    </template>
  </dialog>
</template>
