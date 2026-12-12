import {expect,test} from 'bun:test'
import {terminalMessages} from './terminal'
import {coloredChunks,flagChunks} from './terminalColors'
import {messageRows,initialStreamMode} from './traffic'
import {mergeMessages} from './live'
test('UTF-8 streams default to terminal while raw still defaults to hex',()=>{
 expect(initialStreamMode('utf8')).toBe('terminal');expect(initialStreamMode('raw')).toBe('bytes');expect(initialStreamMode('http')).toBe('decoded')
})
test('terminal text uses payload values, capture order, ANSI and prompts without added field names/newlines',()=>{
 const messages=messageRows({items:[{message_id:'b',stream_sequence:2,occurred_ms:1,direction:1,fields:{'utf8.text':{type:'string',value:'name\n'}}},{message_id:'a',stream_sequence:1,occurred_ms:1,direction:2,fields:{'utf8.text':{type:'string',value:'\x1b[32mName: \x1b[0m'}}}],next_cursor:null})
 const ordered=mergeMessages([],messages)
 expect(terminalMessages(ordered,'both').chunks.map(c=>c.text).join('')).toBe('\x1b[32mName: \x1b[0mname\n')
 expect(terminalMessages(ordered,'1').chunks.map(c=>c.text)).toEqual(['name\n'])
})
test('terminal preview stays bounded at 1 MiB when the newest chunk fills the whole budget',()=>{
 const rows=messageRows({items:[{message_id:'a',direction:2,fields:{'utf8.text':{type:'string',value:'old'}}},{message_id:'b',direction:2,fields:{'utf8.text':{type:'string',value:'x'.repeat(1024*1024)}}}],next_cursor:null})
 const result=terminalMessages(rows,'both');expect(result.chunks.map(c=>c.text).join('').length).toBe(1024*1024);expect(result.truncated).toBe(true)
})
test('highlight_covers_the_retained_stream',()=>{
 // The retained stream is up to 1 MiB and both cap (text tail) and scan
 // (flag highlight) must cover it, staying bounded.
 const rows=messageRows({items:[
  {message_id:'a',stream_sequence:1,direction:1,fields:{'utf8.text':{type:'string',value:'x'.repeat(300*1024)+'FLAG{early}'}}},
  {message_id:'b',stream_sequence:2,direction:1,fields:{'utf8.text':{type:'string',value:'FLAG{late}'}}}],next_cursor:null})
 const transcript=terminalMessages(rows,'both')
 expect(transcript.truncated).toBe(false)
 expect(transcript.chunks.map(c=>c.text).join('').length).toBeGreaterThan(300*1024)
 const pattern=/FLAG\{[a-z]+\}/g
 const flagged=flagChunks(coloredChunks(transcript.chunks),pattern)
 const washes=flagged.map(c=>c.text).join('').match(/\x1b\[48;2;61;46;18m/g)
 expect(washes).toHaveLength(2)
})
test('an evicted middle is shown as an explicit gap, never as one contiguous transcript',()=>{
 const rows=messageRows({items:[
  {message_id:'a',stream_sequence:1,direction:1,fields:{'utf8.text':{type:'string',value:'head'}}},
  {message_id:'b',stream_sequence:9,direction:1,fields:{'utf8.text':{type:'string',value:'tail'}}}],next_cursor:null})
 const result=terminalMessages(rows,'both',{text:'Middle evicted by quota (42 bytes)',toSeq:5})
 expect(result.chunks.map(c=>c.text)).toEqual(['head','Middle evicted by quota (42 bytes)','tail'])
 expect(result.ordered).toBe(true)
})
test('live parsed invalid spans carry bytes separately from valid UTF-8 text',()=>{
 const rows=messageRows({items:[{message_id:'a',direction:2,fields:{'utf8.text':{type:'string',value:'A�B'},'utf8.spans':{type:'list',value:[{type:'string',value:'A'},{type:'bytes',value:[255]},{type:'string',value:'B'}]}}}],next_cursor:null})
 expect(terminalMessages(rows,'both').chunks.map(c=>[c.kind??'text',c.text])).toEqual([['text','A'],['hex','[ff]'],['text','B']])
})
