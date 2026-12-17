"use strict";
let fs,uid,P,active,layout,side,shelf,clipboard,workspaces,hidden,zoomed=false,settings,toolset,editing,dialog,drag,noticeTimer,searchMode,caseSensitive,matchFull,regex;
const toolsDefault=['back','forward','up','refresh','|','folder-new','document','copy','paste','rename','batch-rename','forwardCopy','move','trash','terminal','~','search','hidden','sidebar','|','single','dual','stacked','workspace-new','|','view-details','theme','settings'];
const titles={
back:['后退','Back'],forward:['前进','Forward'],up:['向上','Up'],refresh:['刷新','Refresh'],'folder-new':['新建文件夹','New folder'],document:['新建文件','New file'],copy:['复制','Copy'],paste:['粘贴','Paste'],rename:['重命名','Rename'],'batch-rename':['批量重命名','Batch rename'],forwardCopy:['复制到另一栏','Copy to other pane'],move:['移动到另一栏','Move to other pane'],trash:['删除','Delete'],terminal:['终端','Terminal'],search:['搜索','Search'],hidden:['显示隐藏项','Show hidden items'],sidebar:['侧边栏','Sidebar'],single:['单栏','Single pane'],dual:['左右双栏','Side by side'],stacked:['上下双栏','Stacked'],'workspace-new':['工作区','Workspaces'],'view-details':['显示方式','View mode'],theme:['切换主题','Toggle theme'],settings:['设置','Settings'],tree:['树形列表','Tree view'],plus:['新建标签页','New tab'],'tab-list':['所有标签页','All tabs'],'tab-left':['向左滚动','Scroll left'],'tab-right':['向右滚动','Scroll right'],edit:['编辑工具栏','Edit toolbar'],cut:['剪切','Cut'],preview:['快速预览','Quick preview'],collect:['放入文件驿站','Add to File Shelf'],open:['打开','Open'],close:['关闭标签页','Close tab'],remove:['移出驿站','Remove from shelf'], '|':['分隔线','Separator'],'~':['弹性间隔','Flexible space'],home:['主目录','Home'],desktop:['桌面','Desktop'],docs:['文档','Documents'],download:['下载','Downloads'],pictures:['图片','Pictures'],projects:['项目文件','Projects'],wall:['风景壁纸','Landscapes'],shelf:['文件驿站','File Shelf'],favorites:['收藏夹','Favorites'],places:['常用目录','Places'],drives:['磁盘与位置','Drives & locations'],workspace:['工作区','Workspace'],lock:['锁定标签页','Lock tab'],unlock:['解锁标签页','Unlock tab'],duplicate:['复制标签页','Duplicate tab'],newtab:['在新标签页打开','Open in new tab'],clear:['清空','Clear'],reset:['恢复默认','Restore defaults'],done:['完成','Done'],cancel:['取消','Cancel'],save:['保存','Save'],all:['全选','Select all'],details:['详细信息','Details'],grid:['大图标','Large icons'],root:['此电脑','This PC'],help:['演示帮助','Demo help'],undo:['撤销','Undo'],shelfPaste:['粘贴到当前目录','Paste into current folder']
};
const label=k=>titles[k]?t(...titles[k]):k;
function newTab(dir,view='details',tree=false){return {dir,back:[],next:[],view,tree,expanded:[],sel:[],anchor:null,sort:'name',desc:false,query:'',scroll:0,locked:false}}
const pane=(...tabs)=>({tabs,i:0,defaultTree:false});
const tab=(i=active)=>P[i].tabs[P[i].i];
const nm=id=>fs[id]?(fs[id].custom||t(fs[id].zh,fs[id].en)):''; 
const folder=id=>fs[id]?.kind==='folder';
function children(id){return Object.keys(fs).filter(x=>fs[x].parent===id&&(hidden||!fs[x].hidden))}
function ancestors(id){
 const a=[];while(id&&fs[id]){a.unshift(id);id=fs[id].parent}return a
}
function address(id){return ancestors(id).slice(1).map(nm).join('\\')+(fs[id]?.drive?'\\':'')||nm('root')}
function findDir(str){
 const q=str.trim().replaceAll('/','\\').replace(/\\+$/,'').toLowerCase();
 return Object.keys(fs).find(i=>folder(i)&&[address(i).replace(/\\$/,''),nm(i)==='root'?'':ancestors(i).slice(1).map(x=>fs[x].en).join('\\')].some(s=>s.toLowerCase()===q))
}
function fileType(name){return ({md:'text',txt:'text',pdf:'pdf',xlsx:'sheet',csv:'sheet',zip:'archive',json:'code',js:'code',html:'code',svg:'image',mp3:'preview-music',png:'image',jpg:'image',pptx:'slides',docx:'document'})[name.split('.').pop().toLowerCase()]||'file'}
function put(id,parent,zh,eng=zh,size='',more={}){
 fs[id]={parent,zh,en:eng,kind:size?fileType(eng):'folder',size,when:'2026-12-'+String(17-(uid%9)).padStart(2,'0')+' '+(10+uid%9)+':'+String((uid*13)%60).padStart(2,'0'),...more};uid++;return id
}
function createFS(){
 fs={};uid=1;put('root',null,...titles.root);
 for(const [d,free,width] of [['C',98.3,69],['D',475.6,43],['E',412.5,21],['Z',23,64]]){
 put(d,'root',d+':',d+':','',{drive:true,free,width})}
 function dir(id,p,zh,us){return put(id,p,zh||titles[id][0],us||titles[id][1])}
 dir('users','C','用户','Users');dir('home','users','Mobius','Mobius');
 for(const id of ['desktop','docs','download','pictures'])dir(id,'home');
 dir('wall','pictures');dir('projects','D');dir('design','projects','设计素材','Design assets');dir('product','projects','产品原型','Prototypes');dir('web','projects','官网设计','Website');dir('photo','projects','摄影作品','Photography');dir('archive','projects','归档','Archive');dir('icons','design','图标','Icons');dir('branding','design','品牌手册','Branding');dir('old','archive','2025','2025');dir('backup','E','备份','Backups');dir('shared','Z','团队共享','Shared');
 put('guide','projects','项目说明.md','Readme.md','2.4 KiB');put('plan','projects','开发计划.xlsx','Roadmap.xlsx','36.8 KiB');put('pdf','projects','产品手册.pdf','Product guide.pdf','1.2 MiB');put('bundle','projects','设计稿.zip','Design.zip','6.4 MiB');put('config','projects','config.json','config.json','643 B');put('notes','projects','会议纪要.txt','Minutes.txt','1.8 KiB');put('hide','projects','.gitignore','.gitignore','56 B',{hidden:true});
 for(const [i,n] of ['雪山湖泊','落日余晖','青山云雾','暮色山谷','蔚蓝海岸','霞光','雪峰','北极光'].entries()){
 const e=['Alpine lake','Sunset','Evergreen','Twilight','Blue coast','Afterglow','Summit','Aurora'][i];
 put('img'+i,'wall',n+'.jpg',e+'.jpg',(1.5+i*.3).toFixed(1)+' MiB',{art:i})
 }
 put('logo','icons','XFM.svg','XFM.svg','1.6 KiB',{logo:true});put('site','web','index.html','index.html','12.6 KiB');put('diagram','product','交互流程.pdf','User flows.pdf','1.8 MiB');
 put('lake','photo','湖畔.png','Lake.png','3.2 MiB',{art:0});put('sky','design','天空.png','Sky.png','2.8 MiB',{art:7});
 put('x','desktop','XFM 使用指南.pdf','XFM guide.pdf','500 KiB');put('zip','download','XFM-Windows.zip','XFM-Windows.zip','9.5 MiB');put('log','docs','工作日志.txt','Journal.txt','6.4 KiB');put('budget','docs','预算.xlsx','Budget.xlsx','14.6 KiB');
 put('read','branding','品牌说明.md','Brand notes.md','3.1 KiB');put('backup1','backup','XFM-Backup.zip','XFM-Backup.zip','7.4 MiB');put('report','shared','周报.docx','Report.docx','23 KiB');
}
function resetDemo(){
 win().style.removeProperty('--split');
 createFS();P=[pane(newTab('projects'),newTab('download'),newTab('docs')),pane(newTab('wall','grid'),newTab('desktop'))];
 active=0;layout='dual';side=true;shelf=[];workspaces=[];clipboard=null;dialog=null;drag=null;editing=false;hidden=false;settings={outlines:'selected',follow:false,nav:false,labels:false,close:'hover',favorites:['projects','wall'],folded:[]};toolset=toolsDefault.slice();searchMode=1;caseSensitive=matchFull=regex=false;
 if(innerWidth<=720){side=false;layout='stacked'}
 render()
}
function fileIcon(id,size=16){return icon(fs[id].drive?'disk':id==='root'?'desktop':fs[id].kind,size)}
function type(id){return folder(id)?t('文件夹','Folder'):nm(id).split('.').pop().toUpperCase()+t(' 文件',' file')}
const bytes=id=>parseFloat(fs[id].size)*(/MiB/.test(fs[id].size)?1048576:/KiB/.test(fs[id].size)?1024:1)||0;
function sorted(ids,a){
 return ids.sort((x,y)=>Number(folder(y))-Number(folder(x))||(a.desc?-1:1)*(a.sort==='size'?bytes(x)-bytes(y):a.sort==='name'&&!a.sorted&&fs[x].parent===fs[y].parent?0:(a.sort==='when'?fs[x].when:a.sort==='type'?type(x):nm(x)).localeCompare(a.sort==='when'?fs[y].when:a.sort==='type'?type(y):nm(y),en?'en':'zh',{numeric:true})))
}
function rows(a){
 const list=[];
 if(a.query){
  const norm=s=>caseSensitive?s:s.toLowerCase();
  let test=s=>matchFull?norm(s)===norm(a.query):norm(s).includes(norm(a.query));
  if(regex){
    // Only accept a bounded subset of expressions in this interactive example.
    if(a.query.length>64||/[(){}|+*?]/.test(a.query.replaceAll('.*',''))||a.query.split('.*').length>3)return [];
    try{let re=new RegExp(matchFull?'^'+a.query+'$':a.query,caseSensitive?'':'i');test=s=>re.test(s)}catch{return []}
  }
  const items=Object.keys(fs).filter(id=>{
    const path=ancestors(id);
    return id!=='root'&&!fs[id].drive&&(hidden||!path.some(x=>fs[x].hidden))&&(searchMode===2||(searchMode===0?fs[id].parent===a.dir:id!==a.dir&&path.includes(a.dir)))&&test(nm(id))
  });
  return sorted(items,a).map(id=>[id,0])
 }
 function walk(parent,depth){
  for(const id of sorted(children(parent),a)){
   list.push([id,depth]);if(a.tree&&a.view==='details'&&a.expanded.includes(id)&&folder(id))walk(id,depth+1)
  }
 }
 walk(a.dir,0);return list
}
function choose(id,multi,range){
 const a=tab(),ids=rows(a).map(x=>x[0]);let u=ids.indexOf(a.anchor),v=ids.indexOf(id);
 if(range&&u>=0&&v>=0)a.sel=ids.slice(Math.min(u,v),Math.max(u,v)+1);
 else {a.sel=multi?(a.sel.includes(id)?a.sel.filter(x=>x!==id):[...a.sel,id]):[id];a.anchor=id}
}
function go(id,history=true){
 if(!folder(id))return;
 const a=tab();if(a.locked&&id!==a.dir)return addTab(id);
 if(history&&id!==a.dir){a.back.push(a.dir);a.next=[]}
 Object.assign(a,{dir:id,query:'',sel:[],anchor:null,expanded:[],scroll:0});render()
}
function addTab(id=tab().dir){const p=P[active],view=p.defaultTree?'details':tab().view;p.i=p.tabs.length;p.tabs.push(newTab(id,view,p.defaultTree));render()}
function changeTab(i){P[active].i=i;render()}
function closeTab(i){
 let p=P[active];if(p.tabs.length===1||p.tabs[i]?.locked)return say(t('当前标签已锁定或为最后一页','Locked or last tab'));
 p.tabs.splice(i,1);if(i<p.i||p.i===p.tabs.length)p.i--;render()
}
function unique(parent,base,skip){
 const taken=s=>childrenAll(parent).some(id=>id!==skip&&nm(id).toLowerCase()===s.toLowerCase());
 let s=base,n=2;while(taken(s))s=base.replace(/(\.[^.]+)?$/,(_,ext)=>' ('+(n++)+')'+(ext||''));return s
}
const childrenAll=id=>Object.keys(fs).filter(x=>fs[x].parent===id);
function writable(id){return fs[id]&&!fs[id].drive&&!['root','users','home','docs','desktop','download','pictures'].includes(id)}
function transfer(ids,to,move=false){
 ids=ids.filter(id=>writable(id)&&!ancestors(id).slice(0,-1).some(p=>ids.includes(p)));
 if(!ids.length||!folder(to)||to==='root'||ids.some(id=>ancestors(to).includes(id)))return say(t('不能复制或移动到这里','Cannot transfer here'));
 if(move&&ids.every(x=>fs[x].parent===to))return say(t('源与目标相同','Already in this folder'));
 if(move)return ask(t('移动到 ','Move to ')+nm(to)+'?',()=>performTransfer(ids,to,true));
 performTransfer(ids,to,false)
}
function performTransfer(ids,to,move){
 if(!move){
  const items=Object.keys(fs);
  if(items.length+items.filter(x=>ancestors(x).some(k=>ids.includes(k))).length>500)
   return say(t('演示最多容纳 500 项, 可重置后继续','Demo limit of 500 items. Reset to continue'))
 }
 const duplicate=(id,d)=>{
   const kids=childrenAll(id),key='f'+uid++;fs[key]={...fs[id],parent:d,custom:unique(d,nm(id))};kids.forEach(k=>duplicate(k,key));return key
 };
 let out=[];
 for(const id of ids)if(move){if(fs[id].parent!==to){fs[id].custom=unique(to,nm(id));fs[id].parent=to}out.push(id)}else out.push(duplicate(id,to));
 if(move)clipboard=null;
 for(const p of P)for(const a of p.tabs){
   if(a.dir===to&&!a.query){a.sel=out;a.scroll=0}
   else if(move)a.sel=a.sel.filter(i=>!ids.includes(i))
 }
 render();say((move?t('已移动','Moved'):t('已复制','Copied'))+' '+ids.length+' → '+nm(to))
}
function sanitize(){
 for(const p of P)for(const a of p.tabs){
 if(!fs[a.dir]){a.dir='home';a.query=''}
 for(const k of ['sel','expanded','back','next'])a[k]=a[k].filter(x=>fs[x])
 }
 shelf=shelf.filter(id=>fs[id]);settings.favorites=settings.favorites.filter(id=>fs[id]);
 if(clipboard)clipboard.ids=clipboard.ids.filter(x=>fs[x])
}
function del(){
 const ids=tab().sel.filter(writable);
 if(!ids.length)return say(t('不能删除此项目','Cannot delete this item'));
 ask(t('从演示中删除所选项目及其内容?','Delete selected demo items and their contents?'),()=>{
 const gone=Object.keys(fs).filter(i=>ancestors(i).some(k=>ids.includes(k)));
 gone.forEach(x=>delete fs[x]);sanitize();render();say(t('已删除, 重置演示可恢复','Deleted. Reset the demo to restore.'))})
}
function collect(ids){
 shelf=[...new Set([...shelf,...ids.filter(writable)])];side=true;settings.folded=settings.folded.filter(k=>k!=='shelf');render();say(t('已放入文件驿站','Added to File Shelf'))
}
