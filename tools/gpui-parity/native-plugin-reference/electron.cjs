const {app,BrowserWindow,protocol}=require('electron');
const fs=require('node:fs'),path=require('node:path');
const output=process.env.PLUGIN_ORACLE_OUTPUT;
if(!output || !process.env.PLUGIN_ORACLE_DIST || process.env.PARITY_PRIVATE_DISPLAY!=='1') throw new Error('Explicit output, build directory and a private display are required');
fs.mkdirSync(output,{recursive:true});
app.setPath('userData',path.join(output,'userData'));
app.commandLine.appendSwitch('disable-gpu');
app.commandLine.appendSwitch('disable-background-networking');
app.whenReady().then(async()=>{
 protocol.handle('https',()=>new Response(fs.readFileSync('apps/desktop-gpui/tests/fixtures/photo.png'),{headers:{'Content-Type':'image/png'}}));
 const w=new BrowserWindow({width:1440,height:1000,useContentSize:true,frame:false,show:true,webPreferences:{contextIsolation:true,nodeIntegration:false}});
 w.webContents.on('console-message',(_e,level,message)=>console.log(level,message));
 w.webContents.on('did-fail-load',(_e,code,message)=>console.log('LOAD',code,message));
 await w.loadFile(path.join(process.env.PLUGIN_ORACLE_DIST,'index.html'));
 const fixtures={genui:JSON.parse(fs.readFileSync('apps/desktop-gpui/tests/fixtures/genui/all-blocks.json')),quota:JSON.parse(fs.readFileSync('apps/desktop-gpui/tests/fixtures/quota.json')),memory:JSON.parse(fs.readFileSync('apps/desktop-gpui/tests/fixtures/memory.json'))};
 await w.webContents.executeJavaScript(`window.fixtures=${JSON.stringify(fixtures)}`);
 for(const [plugin,name]of[['hermes-genui','genui'],['quota','quota'],['hermes-memory-ui','memory'],['better-session-appearance','appearance']]){
  await w.webContents.executeJavaScript(`window.scrollTo(0,0);window.renderSurface(${JSON.stringify(plugin)},'page')`);
  await new Promise(r=>setTimeout(r,700));
  const state=await w.webContents.executeJavaScript(`({text:document.getElementById('surface')?.innerText,height:Math.max(...[...document.querySelectorAll('*')].filter(e=>e.clientHeight>0).map(e=>e.scrollHeight)),scrolls:[...document.querySelectorAll('*')].filter(e=>e.scrollHeight>e.clientHeight+20&&e.clientHeight>100).map(e=>({tag:e.tagName,cls:e.className,h:e.scrollHeight,c:e.clientHeight})),buttons:[...document.querySelectorAll('button')].map(b=>b.innerText)})`);
  fs.writeFileSync(path.join(output,name+'.json'),JSON.stringify(state,null,2));
  if(name==='appearance'){
    await w.webContents.executeJavaScript(`document.querySelector('[aria-label="Session idle glyph"]')?.click()`);await new Promise(r=>setTimeout(r,200));
   }
   const pages=name==='genui'?Math.ceil(state.height/850):1;
  for(let i=0;i<pages;i++){
   await w.webContents.executeJavaScript(`window.scrollTo(0,${i*900});for(const e of document.querySelectorAll('*'))if(e.scrollHeight>e.clientHeight+20&&e.clientHeight>300)e.scrollTop=${i*850}`);await new Promise(r=>setTimeout(r,100));
   const img=await w.webContents.capturePage();fs.writeFileSync(path.join(output,name+'-'+i+'.png'),img.toPNG());
  }
 }
 w.destroy();app.quit();
}).catch(e=>{console.error(e);app.exit(1)});
