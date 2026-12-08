// Build the actual read-only reference modules with a synthetic host adapter.
import { createRequire } from 'node:module';
import { resolve, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
const reference=process.argv[2],output=process.argv[3];
if(!reference||!output) throw new Error('Usage: node build.mjs REFERENCE_ROOT OUTPUT_DIRECTORY');
const here=dirname(fileURLToPath(import.meta.url));
const require=createRequire(resolve('apps/desktop/package.json'));
const {build}=await import(require.resolve('vite'));
const tailwind=(await import(require.resolve('@tailwindcss/vite'))).default;
const aliases={'@hermes/plugin-sdk':join(here,'sdk.tsx'),'@':resolve('apps/desktop/src')};
for(const [id,relative]of Object.entries({genui:'plugins/hermes-genui/desktop',quota:'desktop-plugins/quota',memory:'desktop-plugins/hermes-memory-ui',appearance:'desktop-plugins/better-session-appearance'})) aliases['@reference/'+id]=resolve(reference,relative,'plugin.js');
for(const id of ['react','react-dom','nanostores','@nanostores/react','@tanstack/react-query']) aliases[id]=resolve('apps/desktop/node_modules',id);
await build({root:here,configFile:false,base:'./',plugins:[{name:'reference-sources',enforce:'pre',transform(code,id){if(id.endsWith('/styles.css'))return code.replace('/* REFERENCE_TAILWIND_SOURCES */',`@source "${resolve(reference,'desktop-plugins')}";`)}},tailwind()],resolve:{alias:aliases},build:{outDir:resolve(output),emptyOutDir:true}});
