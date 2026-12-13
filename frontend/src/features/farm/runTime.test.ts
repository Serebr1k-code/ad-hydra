import {expect,test} from 'bun:test'
import {runDuration,runStatusLabel,exitCodeLabel,targetFlagLabel} from './runTime'
import type {FarmRun} from './types'
const run:FarmRun={id:'r',exploit_id:'e',status:'running',created_at:100,started_at:110,initiated_by:'u',version:'1'}
test('run duration excludes queue time, advances while running and stops at finish',()=>{
 expect(runDuration(run,175)).toBe('1m 5s')
 expect(runDuration({...run,finished_at:123,status:'succeeded'},1000)).toBe('13s')
 expect(runDuration({...run,started_at:null,status:'queued'},175)).toBe('Not started')
 expect(runDuration({...run,status:'interrupted'},175)).toBe('Duration unavailable')
 expect(runDuration({...run,finished_at:110+3661},1000)).toBe('1h 1m 1s')
})
test('run status labels are plain and keep unknown values visible',()=>{
 expect(runStatusLabel('queued')).toBe('Queued')
 expect(runStatusLabel('running')).toBe('Running')
 expect(runStatusLabel('succeeded')).toBe('Finished')
 expect(runStatusLabel('failed')).toBe('Failed')
 expect(runStatusLabel('cancelled')).toBe('Cancelled')
 expect(runStatusLabel('timeout')).toBe('Timed out')
 expect(runStatusLabel('interrupted')).toBe('Interrupted')
 expect(runStatusLabel('mystery')).toBe('mystery')
})
test('a run that never started shows "Not run", never a fake "Pending" exit code',()=>{
 expect(exitCodeLabel(undefined)).toBe('Not run')
 expect(exitCodeLabel(null)).toBe('Not run')
 expect(exitCodeLabel(0)).toBe('0')
 expect(exitCodeLabel(2)).toBe('2')
})
test('the per-team flag counts use the team name, never a raw target id',()=>{
 const teams=[{id:'t-1',name:'Aquarius'},{id:'t-2',name:'Pisces'}]
 expect(targetFlagLabel('t-1',teams)).toBe('Aquarius')
 expect(targetFlagLabel('t-1',[])).toBe('t-1')
 expect(targetFlagLabel('t-missing',teams)).toBe('t-missing')
})
