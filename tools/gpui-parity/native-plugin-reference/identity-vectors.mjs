// Regenerate compatibility vectors from the actual read-only GenUI core readers.
import {createRequire} from 'node:module';
import {resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
const reference=process.argv[2];
if(!reference) throw new Error('Usage: node identity-vectors.mjs REFERENCE_ROOT');
const require=createRequire(resolve('apps/desktop/package.json'));
const {build}=require('esbuild');
const reader=resolve(reference,'plugins/hermes-genui/web/src/core/readBlocks');
const identity=resolve(reference,'plugins/hermes-genui/web/src/core/living-identity');
const catalog=JSON.parse(readFileSync('apps/desktop-gpui/tests/fixtures/genui/all-blocks.json','utf8'));
const code=`import {readBlocks} from ${JSON.stringify(reader)};
import {eachSlot} from ${JSON.stringify(identity)};
const check={type:'checklist',items:['One','Two']};
const form={type:'form',id:'trip',fields:[{id:'name',kind:'text',required:true}]};
const fixtures=[{blocks:[check]},{blocks:[form]},{blocks:[{type:'section',title:'Tasks',children:[check,form]}]},
{blocks:[{type:'checklist',title:'Café 😀',items:['東京 🧪',{text:'Crème',owner:'Zoë'}]}]},
{blocks:[{type:'form',id:'voyage',title:'旅 🌌',fields:[{id:'name',kind:'text',label:'Prénom 😀',value:'Chloé',required:true}]}]}];
fixtures.push(${JSON.stringify(catalog)});
const result=fixtures.map(board=>{const slots=[];eachSlot(readBlocks(board),(block,full)=>{if(['checklist','form'].includes(block.type))slots.push({kind:block.type,key:'k:'+full})});return {board,slots}});
console.log(JSON.stringify(result,null,2));`;
const result=await build({stdin:{contents:code,loader:'ts',resolveDir:resolve('.')},bundle:true,platform:'node',write:false,nodePaths:[resolve('apps/desktop/node_modules')],loader:{'.css':'empty'}});
const execution=spawnSync(process.execPath,['--input-type=commonjs'],{input:result.outputFiles[0].text,encoding:'utf8',timeout:10000});
if(execution.status!==0) throw new Error(execution.stderr);
process.stdout.write(execution.stdout);
