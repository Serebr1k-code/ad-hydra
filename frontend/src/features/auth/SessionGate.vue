<script setup lang="ts">
import { ref,onMounted,onUnmounted,watch } from 'vue'
import { Button } from '@/components/ui/button'
import LoginForm from './LoginForm.vue'
import ConsoleLayout from '@/components/layout/ConsoleLayout.vue'
import { useSession } from './useSession'
import { parseConsoleMode, type ConsoleMode } from '@/app/consoleMode'
import { setConsoleMode } from '@/app/router'
import { closeEditor } from '@/shared/editor'
import { api } from '@/shared/api/client'
import { useTheme } from '@/app/theme'
const {authenticated,busy,error,initialize,signIn,signOut}=useSession()
const {theme,toggleTheme}=useTheme()
const status = ref('Signed out'),guardConnected=ref<boolean|null>(null)
// The start-up mode of this Core process. Read once after sign-in; an older Core
// without the endpoint, or any failure, leaves the full console.
const mode=ref<ConsoleMode>('full'),modeKnown=ref(false)
function guardStatus(value:string,connected:boolean){status.value=value;guardConnected.value=connected}
function signedOut() { authenticated.value = false; status.value = 'Signed out'; guardConnected.value=null; mode.value='full'; modeKnown.value=false; setConsoleMode('full'); closeEditor() }
watch(authenticated, async value => {
  if(!value) return
  try { mode.value = parseConsoleMode(await api('/system/mode')) } catch { mode.value = 'full' }
  modeKnown.value = true
  setConsoleMode(mode.value)
})
onMounted(() => { window.addEventListener('hydra-session-changed',signedOut); void initialize() })
onUnmounted(() => window.removeEventListener('hydra-session-changed',signedOut))
</script>
<template>
  <header id="hydra-header" :data-guard-connected="authenticated?guardConnected:null" class="flex items-center gap-3 border-b px-5 py-4 sm:gap-4 sm:px-8" :class="authenticated&&guardConnected===false?'border-red-500 bg-red-950 text-red-100':''"><strong class="tracking-widest">HYDRA</strong><span id="status" class="flex-1 text-xs sm:text-sm" :class="authenticated&&guardConnected===false?'text-red-100':'text-muted-foreground'">{{authenticated?status:'Signed out'}}</span><Button id="theme-toggle" variant="outline" class="h-8 px-2.5 text-xs" :aria-label="`Switch to ${theme==='dark'?'OLED':'Dark'} theme`" @click="toggleTheme">{{theme==='dark'?'OLED':'Dark'}}</Button><Button id="logout" v-show="authenticated" :hidden="!authenticated" variant="outline" :disabled="busy" @click="signOut">Sign out</Button></header>
  <main class="mx-auto max-w-[1440px] p-4 sm:p-6">
  <LoginForm v-if="!authenticated" :busy="busy" @submit="signIn"/>
  <ConsoleLayout v-else :mode="mode" :mode-known="modeKnown" @status="guardStatus"/>
  <p id="error" role="alert" class="mt-4 text-sm text-destructive">{{error}}</p>
  </main>
</template>
