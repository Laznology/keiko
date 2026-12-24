/** Ekstraktor statis: parse JS dengan acorn dan evaluasi literal saja, tanpa menjalankan sumber. Pemakaian: node extract-catalog.mjs <repo-9router> <dir-output> */
import * as acorn from "acorn";
import fs from "node:fs";
import path from "node:path";
const [,, repo, outDir] = process.argv;
function lit(n){
  if(!n) return undefined;
  switch(n.type){
    case "Literal": return n.value;
    case "TemplateLiteral": return n.expressions.length? undefined : n.quasis.map(q=>q.value.cooked).join("");
    case "ArrayExpression": return n.elements.map(lit).filter(v=>v!==undefined);
    case "ObjectExpression": { const o={}; for(const p of n.properties){ if(p.type!=="Property") continue; const k=p.key.type==="Identifier"?p.key.name:p.key.value; const v=lit(p.value); if(v!==undefined) o[k]=v; } return o; }
    case "UnaryExpression": { const v=lit(n.argument); return n.operator==="-"&&typeof v==="number"?-v:undefined; }
    case "BinaryExpression": { const a=lit(n.left), b=lit(n.right); if(typeof a==="number"&&typeof b==="number"){ return {"*":a*b,"+":a+b,"-":a-b,"/":a/b}[n.operator]; } if(typeof a==="string"&&typeof b==="string"&&n.operator==="+") return a+b; return undefined; }
    default: return undefined;
  }
}
const regDir = path.join(repo,"open-sse/providers/registry");
const providers=[];
for(const f of fs.readdirSync(regDir).sort()){
  if(!f.endsWith(".js")||f==="index.js") continue;
  const ast=acorn.parse(fs.readFileSync(path.join(regDir,f),"utf8"),{ecmaVersion:"latest",sourceType:"module"});
  const d=ast.body.find(s=>s.type==="ExportDefaultDeclaration");
  if(!d) continue; const p=lit(d.declaration); if(!p||!p.id) continue;
  const t=p.transport||{};
  providers.push({
    id:p.id, alias:p.alias||null, aliases:p.aliases||[], name:p.display?.name||p.id, website:p.display?.website||null,
    color:p.display?.color||null, category:p.category, auth_type:p.authType||(p.category==="oauth"?"oauth":"apikey"),
    priority:p.priority??100, has_free:!!p.hasFree,
    base_url:t.baseUrl||null, format:t.format||"openai", headers:t.headers||{},
    service_kinds:p.serviceKinds||["llm"],
    models:(p.models||[]).filter(m=>m&&m.id).map(m=>({id:m.id,name:m.name||m.id,kind:m.kind||"llm"})),
  });
}
fs.writeFileSync(path.join(outDir,"providers.json"),JSON.stringify(providers,null,1));
// pricing
const past=acorn.parse(fs.readFileSync(path.join(repo,"open-sse/providers/pricing.js"),"utf8"),{ecmaVersion:"latest",sourceType:"module"});
const out={};
for(const s of past.body){ if(s.type==="ExportNamedDeclaration"&&s.declaration?.type==="VariableDeclaration"){ for(const dd of s.declaration.declarations){ if(["MODEL_PRICING","PROVIDER_PRICING","PATTERN_PRICING","FREE_MODEL_NAMESPACES"].includes(dd.id.name)) out[dd.id.name]=lit(dd.init);} } }
fs.writeFileSync(path.join(outDir,"pricing.json"),JSON.stringify(out,null,1));
console.log("providers",providers.length,"models",providers.reduce((a,p)=>a+p.models.length,0),"pricing",Object.keys(out.MODEL_PRICING||{}).length, (out.PATTERN_PRICING||[]).length);
