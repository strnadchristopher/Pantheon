import './styles.css'

import appearance from '@reference/appearance'
import genui from '@reference/genui'
import memory from '@reference/memory'
import quota from '@reference/quota'
import { QueryClient,QueryClientProvider } from '@tanstack/react-query'
import React from 'react'
import { createRoot } from 'react-dom/client'

import { bundles,TooltipProvider } from './sdk'
window.sent=[]
const contributions=[]

function ctx(id){const storage=new Map();

return {register:c=>{contributions.push({plugin:id,...c});

return ()=>{}},registerSettingsPage:()=>()=>{},onDispose:()=>{},setInterval:()=>()=>{},onEvent:()=>()=>{},storage:{get:(k,f)=>storage.get(k)??f,set:(k,v)=>storage.set(k,v)},i18n:{register:b=>bundles[id]=b.en,t:key=>bundles[id]?.[key]??key},rest:async(path,init)=>{
 if(id==='hermes-genui'){return path.endsWith('/state')?{state:{}}:window.fixtures.genui}

 if(id==='hermes-memory-ui'){return window.fixtures.memory}

 return {}
}}}

for(const p of [genui,quota,memory,appearance]){p.register(ctx(p.id))}

window.renderSurface=(plugin,surface)=>{
 const list=contributions.filter(c=>c.plugin===plugin)
 let content;

 if(plugin==='hermes-genui'){const c=list.find(c=>c.area==='directive');content=c.data.render({attrs:{id:'7f3a09bc'},sessionId:'fixture-seed',streaming:false})}
 else if(plugin==='better-session-appearance'){content=<div style={{display:'flex',gap:16,padding:20}}><span>Native plugin fixture</span>{list.filter(c=>['leading','trailing'].includes(c.area)).map(c=><React.Fragment key={c.id}>{c.data.render({sessionId:'fixture-seed'})}</React.Fragment>)}</div>}
 else {const c=list.find(c=>c.area==='routes');content=c.render()}

 root.render(<QueryClientProvider client={client}><TooltipProvider><main id="surface" style={{padding:24,maxWidth:1100,margin:'auto'}}>{content}</main></TooltipProvider></QueryClientProvider>)
}

const client=new QueryClient({defaultOptions:{queries:{retry:false}}}),root=createRoot(document.getElementById('root'))
