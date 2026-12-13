import {record,type Message} from './traffic'
import {TerminalBytes} from './terminalBytes'
export interface TerminalChunk {id:string;direction:number;text:string;kind?:'hex'}
export interface TerminalTranscript {chunks:TerminalChunk[];ordered:boolean;truncated:boolean}
/** An evicted middle reported by Core: shown as an explicit gap, never joined. */
export interface TerminalGap {text:string;toSeq?:number}
/** The retained stream is up to 1 MiB (flagged-stream protection, Task 14). */
const LIMIT=1024*1024
function bounded(chunks:TerminalChunk[],ordered=true):TerminalTranscript {
 let size=0;const retained:TerminalChunk[]=[];let truncated=false
 for(let i=chunks.length-1;i>=0;i--){const chunk=chunks[i]!;const remaining=LIMIT-size;if(remaining<=0){truncated=true;break}if(chunk.text.length>remaining){retained.unshift({...chunk,text:chunk.text.slice(-remaining)});truncated=true;break}retained.unshift(chunk);size+=chunk.text.length}
 return {chunks:retained,ordered,truncated}
}
export function terminalMessages(messages:Message[],side:'both'|'1'|'2',gap?:TerminalGap):TerminalTranscript {
 const built:{chunk:TerminalChunk;seq?:number}[]=[]
 for(const message of messages){if(side!=='both'&&String(message.direction)!==side)continue
  const seq=typeof message.stream_sequence==='number'?message.stream_sequence:undefined
  const spans=record(message.fields['utf8.spans']);if(spans.type==='list'&&Array.isArray(spans.value)){for(const [index,item] of spans.value.entries()){const span=record(item);if(span.type==='string'&&typeof span.value==='string')built.push({chunk:{id:message.message_id+':'+index,direction:Number(message.direction),text:span.value},seq});else if(span.type==='bytes'&&Array.isArray(span.value))built.push({chunk:{id:message.message_id+':'+index,direction:Number(message.direction),text:'['+span.value.map((b:number)=>b.toString(16).padStart(2,'0')).join(' ')+']',kind:'hex'},seq})}}else{const field=record(message.fields['utf8.text']);if(field.type==='string'&&typeof field.value==='string')built.push({chunk:{id:message.message_id,direction:Number(message.direction),text:field.value},seq});else if(typeof message.display_text==='string'&&message.display_text!=='')built.push({chunk:{id:message.message_id,direction:Number(message.direction),text:message.display_text},seq});else if(typeof message.preview==='string'&&message.preview!=='')built.push({chunk:{id:message.message_id,direction:Number(message.direction),text:message.preview},seq})}
 }
 // Core reported an evicted middle: mark the gap between the retained head
 // and tail explicitly instead of joining them into one transcript.
 if(gap&&typeof gap.toSeq==='number'){
  const tailStart=built.findIndex(item=>typeof item.seq==='number'&&item.seq>gap.toSeq!)
  if(tailStart>0)built.splice(tailStart,0,{chunk:{id:'flag-context-gap',direction:0,text:gap.text}})
 }
 return bounded(built.map(item=>item.chunk))
}
