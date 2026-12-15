import { createRouter, createWebHashHistory } from 'vue-router'
import { redirectFor, type ConsoleMode } from '@/app/consoleMode'

export const router = createRouter({
  history:createWebHashHistory(),
  routes:[
  // The root goes to Traffic in full mode and to Farm in farm mode.
  {path:'/',redirect:()=>redirectFor(currentMode,'/traffic') ?? '/traffic'},
  {path:'/services',component:()=>import('@/features/services/ServicesPage.vue')},
  {path:'/filters',component:()=>import('@/features/filters/FiltersPage.vue')},
  {path:'/filters/:id',component:()=>import('@/features/filters/FiltersPage.vue')},
  {path:'/traffic',component:()=>import('@/features/traffic/TrafficPage.vue')},
  {path:'/traffic/:id',component:()=>import('@/features/traffic/TrafficPage.vue')},
  {path:'/farm',component:()=>import('@/features/farm/FarmPage.vue')},
  {path:'/flags',component:()=>import('@/features/flags/FlagsPage.vue')},
  {path:'/mirroring',component:()=>import('@/features/mirroring/MirroringPage.vue')},
  {path:'/users',component:()=>import('@/features/users/UsersPage.vue')},
  {path:'/settings',component:()=>import('@/features/settings/SettingsPage.vue')},
  {path:'/:pathMatch(.*)*',redirect:'/traffic'},
  ],
})

// Set by SessionGate once Core reports its mode. Until then the guard is inert,
// so the first navigation is never redirected on a guess.
let currentMode: ConsoleMode = 'full'
router.beforeEach(to => redirectFor(currentMode, to.fullPath) ?? true)

/** Apply the mode Core reported and leave any page this mode does not serve. */
export function setConsoleMode(mode: ConsoleMode) {
  currentMode = mode
  const target = redirectFor(mode, router.currentRoute.value.fullPath)
  if (target) void router.replace(target)
}
