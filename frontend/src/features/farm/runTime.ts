import type {FarmRun} from './types'
export function runDuration(run:FarmRun,nowSeconds:number):string {
 if(run.started_at==null)return 'Not started'
 const end=run.finished_at??(run.status==='running'?nowSeconds:null)
 if(end===null)return 'Duration unavailable'
 const seconds=Math.max(0,Math.floor(end-run.started_at))
 const hours=Math.floor(seconds/3600),minutes=Math.floor(seconds%3600/60),rest=seconds%60
 return `${hours?`${hours}h `:''}${hours||minutes?`${minutes}m `:''}${rest}s`
}
const RUN_STATUS_LABELS:Record<string,string>={
 queued:'Queued',running:'Running',succeeded:'Finished',failed:'Failed',
 cancelled:'Cancelled',timeout:'Timed out',interrupted:'Interrupted',
}
export function runStatusLabel(status:string):string {
 return RUN_STATUS_LABELS[status]??status
}
/** A run that never started has no exit code: say so instead of "Pending". */
export function exitCodeLabel(exitCode:number|null|undefined):string {
 return exitCode===null||exitCode===undefined?'Not run':String(exitCode)
}
/** The team name for a per-team flag count; unknown ids stay visible as-is. */
export function targetFlagLabel(targetId:string,teams:Array<{id:string;name:string}>|undefined):string {
 return teams?.find(team=>team.id===targetId)?.name??targetId
}
