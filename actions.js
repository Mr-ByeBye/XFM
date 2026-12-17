"use strict";
const scopes=()=>[t('仅当前目录','Current folder'),t('当前及子目录','Include subfolders'),t('本地和网络磁盘','All drives')];
const editField=e=>e.target.matches('input,select,textarea,[contenteditable]');
const closeMenu=()=>$('.popup',win())?.remove();
function menu(items,anchor){
 closeMenu();const w=win();let rect=w.getBoundingClientRect(),b=anchor?.getBoundingClientRect?.();
 let x=(b?.left??anchor?.clientX??rect.left+30)-rect.left,y=(b?.bottom??anchor?.clientY??rect.top+32)-rect.top;
 const el=document.createElement('div');el.className='popup';el.setAttribute('role','menu');
 el.innerHTML=items.map(v=>{
 if(!v)return '<hr>';
 let [k,n,check,off,hint]=Array.isArray(v)?v:[v];
 return `<button role="menuitem" data-act="${k}" ${off||blocked(k)?'disabled':''}>${esc(n||label(k))}<small>${check?svg('check',14):hint||''}</small></button>`
 }).join('');
 w.append(el);el.style.left=Math.max(2,Math.min(x,w.clientWidth-el.offsetWidth-3))+'px';el.style.top=Math.max(2,Math.min(y,w.clientHeight-el.offsetHeight-3))+'px'
}
function viewMenu(){return [['details',null,tab().view==='details'],['grid',null,tab().view==='grid'],['tree',null,tab().tree],null,...['single','dual','stacked','sidebar','hidden'].map(k=>[k,null,isOn(k)]),null,'edit','settings']}
function fileMenu(id){
 return [...(id?['open',...(folder(id)?['newtab']:[]),['preview',null,false,false,'Space'],null]:['folder-new','document','refresh',null]),'copy','cut','paste','forwardCopy','move',null,'collect',['rename',null,false,false,'F2'],'batch-rename','trash']
}
function settingsView(){
 function check(k,n){return `<label>${n}<input type="checkbox" name="${k}" ${settings[k]?'checked':''}></label>`}
 function select(k,n,opts){return `<label>${n}<select name="${k}">${opts.map(([v,s])=>`<option value="${v}" ${settings[k]===v?'selected':''}>${s}</option>`).join('')}</select></label>`}
 showModal(label('settings'),
 select('outlines',t('标签页轮廓','Tab outlines'),[['all',t('全部标签页','All tabs')],['selected',t('仅选中标签页','Selected only')],['off',t('关闭','Off')]])+
 select('close',t('标签页关闭按钮','Tab close button'),[['always',t('始终显示','Always')],['hover',t('悬停时显示','On hover')],['never',t('始终隐藏','Never')]])+
 check('follow',t('加号跟随最后一个标签页','Place + after the last tab'))+check('nav',t('在地址栏显示导航按钮','Show address bar navigation'))+
 check('labels',t('显示工具栏按钮文字','Show toolbar labels'))+
 `<label>${t('语言','Language')}<select name="lang"><option value="zh">简体中文</option><option value="en" ${en?'selected':''}>English</option></select></label>`+`<label>${t('深色主题','Dark mode')}<input name="dark" type="checkbox" ${dark?'checked':''}></label>`,
 data=>{for(let k of ['nav','labels','follow'])settings[k]=data.has(k);for(let k of ['outlines','close'])settings[k]=data.get(k);
 dismiss();if(dark!==data.has('dark'))switchTheme();if(en!==(data.get('lang')==='en'))switchLang();render()})
}
function openFile(id){if(!id)return;folder(id)?go(id):preview(id)}
function showSpace(anchor){
 menu([['save-workspace',t('保存当前工作区','Save current workspace')],null,...workspaces.map((s,j)=>['load:'+j,s.name]),['default-space',t('打开双栏工作区','Open dual workspace')]],anchor)
}
function nextFile(step){
 const a=tab(),list=rows(a).map(x=>x[0]),id=list[(list.indexOf(dialog?.file||a.sel.at(-1))+step+list.length)%list.length];
 if(id){a.sel=[id];dialog=null;render();preview(id)}
}
function showAddress(el){
 const a=tab(),box=$('.breadcrumb',el);
 box.innerHTML=`<input class="addr" spellcheck="false" autocomplete="off" aria-label="${t('地址','Address')}" value="${esc(address(a.dir))}">`;
 const input=$('.addr',el);input.focus({preventScroll:true});input.select();
 let list=[],index=0;
 function options(){
  closeMenu();const s=input.value.replaceAll('/','\\'),pos=s.lastIndexOf('\\'),dir=findDir(s.slice(0,pos));
  list=pos<0?[]:children(dir||'root').filter(x=>folder(x)&&nm(x).toLowerCase().startsWith(s.slice(pos+1).toLowerCase()));
  if(!list.length)return;
  menu(list.map((x,i)=>['go:'+x,nm(x),index===i]),input);$('.popup').style.width=Math.min(input.offsetWidth,win().clientWidth-8)+'px'
 }
 input.oninput=()=>{index=0;options()};
 input.onkeydown=e=>{
  e.stopPropagation();
  if(e.key==='Escape'){e.preventDefault();render()}
  else if(e.key==='Enter'){
   const id=findDir(input.value)||list[index];if(id)go(id);else say(t('找不到该目录','Folder not found'))
  }else if(list.length&&['ArrowDown','ArrowUp','Tab'].includes(e.key)){
   e.preventDefault();if(e.key==='Tab'){input.value=address(list[index]).replace(/\\$/,'')+'\\';index=0}
   else index=(index+(e.key==='ArrowDown'?1:-1)+list.length)%list.length;options()
  }
 };
 input.onblur=()=>setTimeout(()=>{if(input.isConnected&&document.activeElement!==input){box.outerHTML=breadcrumb(a);closeMenu()}},170)
}
function inlineRename(id){
 if(!writable(id))return say(t('此项目无法重命名','Cannot rename this item'));
 const row=$(`[data-file="${id}"]`,paneEl());if(!row)return;
 const span=$('.filename span',row)||$('span',row);
 row.draggable=false;span.innerHTML=`<input class="rename" maxlength="80" value="${esc(nm(id))}">`;
 const input=$('input',row);input.focus();input.setSelectionRange(0,nm(id).lastIndexOf('.')>0&&!folder(id)?nm(id).lastIndexOf('.'):nm(id).length);
 input.onkeydown=e=>{e.stopPropagation();if(e.key==='Enter')input.blur();if(e.key==='Escape'){input.onblur=null;render()}};
 input.onblur=()=>{
  if(!input.isConnected)return;
  let s=input.value.trim();if(!s||/[\\/:*?"<>|]/.test(s)||/^\.+$/.test(s)||unique(fs[id].parent,s,id)!==s){say(t('名称无效或已存在','Invalid or duplicate name'));input.focus();return}
  fs[id].custom=s;if(!folder(id))fs[id].kind=fileType(s);render()
 }
}
function searchUpdate(str){
 const a=tab();a.query=str;a.sel=[];a.scroll=0;
 $('.results',paneEl()).innerHTML=content(a);
 const box=$('.searchbox'),clear=$('[data-act="clear-search"]',box);
 if(str&&!clear)$('#query').insertAdjacentHTML('afterend',btn('clear-search',svg('close',14),false,false,t('退出搜索','Clear search')));
 if(!str)clear?.remove();
 updateSelection()
}
function updateSelection(){
 const a=tab();
 $$('.entry',paneEl()).forEach(e=>e.classList.toggle('sel',a.sel.includes(e.dataset.file)));
 $('.count',paneEl()).textContent=rows(a).length+' '+t('项','items')+' | '+t('已选','Selected')+' '+a.sel.length+(a.query?' · '+a.query:'');
 $$('.tool>button',win()).forEach(b=>b.disabled=!editing&&blocked(b.dataset.act));
 const i=a.sel[0];$('.status span',win()).textContent=a.sel.length===1?nm(i)+'　'+type(i)+'　'+fs[i].size:''
}
function action(key,anchor){
 const [k,id]=key.split(':'),a=tab(),p=P[active],n=Number(id),first=a.sel[0];closeMenu();
 switch(k){
 case 'go':return go(id);
 case 'newtab':return addTab(first);
 case 'open':return openFile(first);
 case 'preview':return preview();
 case 'peek':return preview(id);
 case 'prev':return nextFile(-1);
 case 'next':return nextFile(1);
 case 'dismiss':return dismiss();
 case 'help':return showModal(label('help'),t('双击打开文件夹, 单击选择, Ctrl 或 Shift 多选. 拖放默认复制, 按住 Shift 拖放可移动. 空格预览, F2 重命名, 右键查看更多操作. 网页演示使用虚拟文件.','Double-click to open, click to select, Ctrl or Shift to select more. Drag to copy, Shift-drag to move. Space previews, F2 renames. Right-click for more. The demo uses virtual files.'));
 case 'max':return zoomDemo();
 case 'min':case 'quit':
  if(zoomed)zoomDemo();win().innerHTML=`<button class="reopen" data-act="reopen">${icon('xfm',52)} ${t('重新打开 XFM 演示','Reopen XFM demo')}</button>`;return;
 case 'reopen':break;
 case 'theme':return switchTheme();
 case 'settings':return settingsView();
 case 'file-menu':return menu(fileMenu(first),anchor);
 case 'view-menu':case 'view-details':case 'layout':return menu(viewMenu(),anchor);
 case 'go-menu':return menu(['back','forward','up','refresh',null,...['root','home','desktop','docs','download','pictures'].map(k=>['go:'+k,nm(k)])],anchor);
 case 'back':if(a.back.length){a.next.push(a.dir);go(a.back.pop(),false)}return;
 case 'forward':if(a.next.length){a.back.push(a.dir);go(a.next.pop(),false)}return;
 case 'up':return go(fs[a.dir].parent);
 case 'refresh':render();return say(t('已刷新','Refreshed'));
 case 'hidden':hidden=!hidden;for(const p of P)for(const x of p.tabs)x.sel=x.sel.filter(i=>hidden||!fs[i].hidden);break;
 case 'sidebar':side=!side;break;
 case 'shelf':side=true;settings.folded=settings.folded.filter(i=>i!=='shelf');break;
 case 'fold':settings.folded=settings.folded.includes(id)?settings.folded.filter(k=>k!==id):[...settings.folded,id];break;
 case 'favorite':case 'unfavorite':{const target=id||a.dir;settings.favorites=settings.favorites.includes(target)?settings.favorites.filter(i=>i!==target):[...settings.favorites,target];break}
 case 'single':case 'dual':case 'stacked':layout=k;win().style.removeProperty('--split');break;
 case 'details':case 'grid':a.view=k;break;
 case 'tree':a.tree=!a.tree;if(a.tree)a.view='details';break;
 case 'tree-all':{
  const enable=!a.tree;
  for(const pp of id==='both'?P:[p]){pp.defaultTree=enable;for(const x of pp.tabs){x.tree=enable;if(enable)x.view='details'}}
  break
 }
 case 'expand':a.expanded=a.expanded.includes(id)?a.expanded.filter(x=>x!==id):[...a.expanded,id];a.sel=[];break;
 case 'plus':return addTab();
 case 'close':return closeTab(n);
 case 'duplicate':return addTab(p.tabs[n].dir);
 case 'lock':p.tabs[n].locked=!p.tabs[n].locked;break;
 case 'tab-list':return menu(p.tabs.map((x,j)=>['tab:'+j,nm(x.dir),j===p.i]),anchor);
 case 'tab':return changeTab(n);
 case 'tab-left':case 'tab-right':$('.tabscroll',paneEl()).scrollBy({left:k==='tab-left'?-125:125,behavior:'smooth'});return;
 case 'sort':a.desc=a.sorted&&a.sort===id?!a.desc:false;a.sort=id;a.sorted=true;break;
 case 'folder-new':case 'document':{
 if(a.dir==='root')return say(t('请先进入磁盘','Open a drive first'));
 const f=k==='folder-new';const name=unique(a.dir,f?label(k):label(k)+'.txt');
 return promptName(label(k),name,s=>{
 if(unique(a.dir,s)!==s)return t('名称已存在','Name exists');const key='n'+uid;
 put(key,a.dir,s,s,f?'':'0 B',{custom:s});a.query='';a.sel=[key];setTimeout(()=>$(`[data-file="${key}"]`,paneEl())?.scrollIntoView({block:'nearest'}))
 })}
 case 'rename':if(a.sel.length===1)return inlineRename(first);if(!a.sel.length)return;
 case 'batch-rename':return promptName(t('批量重命名 · 文件名前缀','Batch rename · Name prefix'),t('项目','Project'),s=>{a.sel.filter(writable).forEach((i,j)=>{fs[i].custom=unique(fs[i].parent,s+'-'+String(j+1).padStart(2,'0')+(folder(i)?'':nm(i).match(/\.[^.]+$/)?.[0]||''),i)})});
 case 'trash':return del();
 case 'copy':case 'cut':if(!a.sel.length)return;clipboard={cut:k==='cut',ids:[...a.sel]};render();return say(label(k)+' · '+clipboard.ids.length);
 case 'paste':if(clipboard?.ids.length)transfer(clipboard.ids,a.dir,clipboard.cut);return;
 case 'forwardCopy':case 'move':return transfer(a.sel,tab(1-active).dir,k==='move');
 case 'collect':return collect(a.sel);
 case 'shelfPaste':return transfer(shelf,a.dir);
 case 'unshelf':shelf=shelf.filter(x=>x!==id);break;
 case 'clear':shelf=[];break;
 case 'search':if(!$('#query')){toolset.push('search');render()}$('#query').focus();$('#query').select();return;
 case 'scope':return menu([...scopes().map((x,j)=>['scope-set:'+j,x,j===searchMode]),null,['case',t('区分大小写','Case sensitive'),caseSensitive],['full',t('匹配完整名称','Match full name'),matchFull]],anchor);
 case 'scope-set':searchMode=n;a.sel=[];break;
 case 'case':caseSensitive=!caseSensitive;a.sel=[];break;
 case 'full':matchFull=!matchFull;a.sel=[];break;
 case 'regex':regex=!regex;a.sel=[];break;
 case 'clear-search':a.query='';a.sel=[];break;
 case 'workspace-new':return showSpace(anchor);
 case 'save-workspace':return promptName(t('工作区名称','Workspace name'),label('workspace')+' '+(workspaces.length+1),s=>{workspaces.push({name:s,P:structuredClone(P),layout,active,side})});
 case 'load':({P,layout,active,side}=structuredClone(workspaces[n]));sanitize();break;
 case 'default-space':layout='dual';active=0;P=[pane(newTab(fs.projects?'projects':'home')),pane(newTab(fs.wall?'wall':'pictures','grid'))];break;
 case 'edit':editing=true;break;
 case 'done':editing=false;break;
 case 'add-sep':toolset.push('|');break;
 case 'add-gap':toolset.push('~');break;
 case 'add-tools':return menu(toolsDefault.filter(k=>!toolset.includes(k)&&!['|','~'].includes(k)).map(k=>['insert:'+k,label(k)]).concat([['add-sep',label('|')],['add-gap',label('~')]]),anchor);
 case 'insert':toolset.push(id);break;
 case 'reset-tools':toolset=toolsDefault.slice();break;
 case 'remove-tool':toolset.splice(n,1);break;
 case 'terminal':return terminal()
 }
 render()
}
function terminal(){
 showModal(t('模拟终端','Demo terminal'),`<div class="console"><pre></pre><input type="text" name="cmd" autocomplete="off" placeholder="ls, cd, pwd, clear, exit"></div>`);
 const field=$('.console input'),out=$('.console pre');let cwd=tab().dir;
 out.textContent=address(cwd)+' > ';$('.dialog').onsubmit=e=>{
 e.preventDefault();const line=field.value.trim(),cmd=line.split(' ')[0],arg=line.slice(cmd.length).trim();field.value='';if(cmd==='exit')return dismiss();
 let value='';
 if(cmd==='ls'||cmd==='dir')value=children(cwd).map(nm).join('   ');
 else if(cmd==='cd'){const d=arg==='..'?fs[cwd].parent:findDir(arg)||children(cwd).find(x=>folder(x)&&nm(x)===arg);if(d)cwd=d;else value=t('找不到目录','No such folder')}
 else if(cmd==='pwd')value=address(cwd);
 else if(cmd!=='clear')value='ls, cd, pwd, clear, exit';
 out.textContent=cmd==='clear'?'':(out.textContent+line+'\n'+value+'\n').slice(-6000);out.textContent+=address(cwd)+' > ';out.scrollTop=out.scrollHeight
 }
}
function example(k){
 if(!$('.desk'))render();
 dismiss();editing=false;
 if(k==='tree'){active=0;layout=innerWidth<=720?'stacked':'dual';go(fs.projects?'projects':'home');tab().tree=true;tab().view='details';tab().expanded=['design'];render()}
 if(k==='preview'){active=1;go(fs.wall?'wall':'pictures');tab().view='grid';tab().sel=children(tab().dir).slice(0,1);render();preview()}
 if(k==='shelf'){side=true;collect([fs.guide?'guide':tab().dir,fs.img1?'img1':'download'])}
 if(k==='workspace'){layout=innerWidth<720?'stacked':'dual';render();showSpace($('[data-act="workspace-new"]'))}
 if(k==='search'){searchMode=2;regex=matchFull=caseSensitive=false;render();action('search');$('#query').value='XFM';searchUpdate('XFM')}
 if(k==='edit')action('edit');
 $('#try').scrollIntoView({block:'center'})
}

function activate(el){
 if(!el||active===+el.dataset.pane)return false;
 active=+el.dataset.pane;$$('.pane').forEach(p=>p.classList.toggle('active',p===el));
 $('.titlebar .path').textContent=address(tab().dir);
 $$('.sideLink').forEach(link=>link.classList.toggle('pressed',link.dataset.target===tab().dir));
 $('.toolrow').outerHTML=toolbar();updateSelection();return true
}
document.addEventListener('scroll',e=>{if(e.target.classList?.contains('listing'))tab(+e.target.closest('.pane').dataset.pane).scroll=e.target.scrollTop},true);
document.addEventListener('input',e=>{if(e.target.id==='query')searchUpdate(e.target.value)});
document.addEventListener('pointerdown',e=>{
 if(!e.target.closest('.popup'))closeMenu()
});
document.addEventListener('click',e=>{
 const el=e.target,w=win();if(!w.contains(el)||editField(e))return;
 if(el.closest('.dialog')&&!el.closest('button'))return;
 if(el.classList.contains('shade'))return dismiss();
 if(dialog&&!el.closest('.dialog'))return;
 const paneNode=el.closest('.pane');activate(paneNode);
 const b=el.closest('[data-act]'),row=el.closest('.entry'),tabEl=el.closest('[data-tab]');
 if(b){if(editing&&b.closest('.tool')&&!b.dataset.act.startsWith('remove-tool:'))return;return action(b.dataset.act,b)}
 if(tabEl){if(+tabEl.dataset.tab!==P[active].i)changeTab(+tabEl.dataset.tab);return}
 w.focus({preventScroll:true});
 if(el.closest('.breadcrumb'))return showAddress(paneNode);
 if(row){
 const id=row.dataset.file;
 if(e.pointerType==='touch'&&tab().sel.includes(id))return openFile(id);
 choose(id,e.ctrlKey||e.metaKey,e.shiftKey);updateSelection();
 }else if(el.closest('.listing')){tab().sel=[];updateSelection()}
});
document.addEventListener('dblclick',e=>{
 const el=e.target;if(el.closest('button,input')||dialog)return;
 const row=el.closest('.entry'),node=el.closest('[data-tab]'),item=el.closest('[data-shelf]');
 if(row)openFile(row.dataset.file);
 else if(node)closeTab(+node.dataset.tab);
 else if(item)preview(item.dataset.shelf);
 else if(el.closest('.tabs'))addTab()
});
document.addEventListener('contextmenu',e=>{
 const el=e.target;if(!win().contains(el)||editField(e)||dialog)return;
 e.preventDefault();activate(el.closest('.pane'));const row=el.closest('[data-file]'),a=tab(),node=el.closest('[data-tab]');
 if(el.closest('.toolrow'))return menu(['edit',['reset-tools',label('reset')],'settings'],e);
 if(el.closest('[data-act="tree"]'))return menu([['tree',label('tree'),a.tree],['tree-all:one',t('切换本栏的所有标签页','Toggle all tabs in pane')],['tree-all:both',t('切换两栏的所有标签页','Toggle all tabs in both panes')]],e);
 if(el.closest('.side-favorites .sideLink'))return menu([['unfavorite:'+el.closest('.sideLink').dataset.target,t('取消收藏','Unfavorite')]],e);
 if(node){const j=node.dataset.tab;return menu(['plus',['duplicate:'+j,label('duplicate')],['lock:'+j,label(P[active].tabs[j].locked?'unlock':'lock')],['close:'+j,label('close')]],e)}
 if(el.closest('.tabs'))return menu(['plus','workspace-new','settings'],e);
 if(el.closest('.shelf'))return menu(['shelfPaste','clear'],e);
 if(row&&!a.sel.includes(row.dataset.file))choose(row.dataset.file);
 if(!row)a.sel=[];updateSelection();menu(fileMenu(row?.dataset.file),e)
});
document.addEventListener('keydown',e=>{
 if(!win().contains(e.target)&&!(zoomed&&e.key==='Escape'))return;
 if(!$('.desk'))return;
 if(e.isComposing)return;
 const key=e.key,ctrl=e.ctrlKey||e.metaKey;
 if($('.popup')&&key==='Escape'){closeMenu();e.preventDefault();return}
 if(dialog){
  if(key==='Escape'||dialog.mode==='preview'&&key===' '){e.preventDefault();dismiss()}
  else if(dialog.mode==='preview'&&['ArrowLeft','ArrowRight'].includes(key)){e.preventDefault();nextFile(key==='ArrowLeft'?-1:1)}
  return
 }
 if(editField(e)){
 if(e.target.id==='query'&&key==='Escape'){e.preventDefault();action('clear-search')}
 if(e.target.id==='query'&&key==='Enter'){e.preventDefault();const first=rows(tab())[0]?.[0];if(first){tab().sel=[first];updateSelection();win().focus({preventScroll:true})}}
 return
 }
 if(key==='Escape'){
 if(editing)action('done');else if(tab().query)action('clear-search');else if(zoomed)zoomDemo();else{tab().sel=[];updateSelection()}return
 }
 if(e.target.matches('button')&&key==='Enter')return;
 const a=tab(),id=a.sel.at(-1);
 if(ctrl&&key.toLowerCase()==='l'){e.preventDefault();return showAddress(paneEl())}
 if(ctrl&&key.toLowerCase()==='a'){e.preventDefault();a.sel=rows(a).map(x=>x[0]);return updateSelection()}
 if(key==='Tab'&&!e.shiftKey&&e.target===win()&&layout!=='single'){e.preventDefault();active=1-active;render();return}
 if(!e.altKey&&key.startsWith('Arrow')){
 e.preventDefault();const list=rows(a).map(x=>x[0]);const next=list[Math.min(list.length-1,Math.max(0,list.indexOf(id)+(['ArrowDown','ArrowRight'].includes(key)?1:-1)))];
 if(next){choose(next,false,e.shiftKey);updateSelection();$(`[data-file="${next}"]`,paneEl()).scrollIntoView({block:'nearest'})}return
 }
 const k=ctrl?({c:'copy',v:'paste',x:'cut',f:'search',t:'plus',w:'close:'+P[active].i,n:e.shiftKey?'folder-new':null})[key.toLowerCase()]:
 e.altKey?({ArrowUp:'up',ArrowLeft:'back',ArrowRight:'forward'})[key]:
 ({' ':'preview',Enter:'open',F2:'rename',F5:'refresh',Delete:'trash',Backspace:'back'})[key];
 if(k){e.preventDefault();if(!blocked(k))action(k)}
});
document.addEventListener('wheel',e=>{
 const s=e.target.closest('.tabscroll');if(!s||s.scrollWidth<=s.clientWidth)return;
 e.preventDefault();s.scrollLeft+=e.deltaY||e.deltaX
},{passive:false});
document.addEventListener('dragstart',e=>{
 const el=e.target;if(!win().contains(el)||dialog)return;
 const row=el.closest('[data-file]'),tNode=el.closest('[data-tab]'),tool=el.closest('.tool'),item=el.closest('[data-shelf]');
 if(row){activate(row.closest('.pane'));if(!tab().sel.includes(row.dataset.file))choose(row.dataset.file);updateSelection();drag={ids:[...tab().sel]}}
 else if(item)drag={ids:[item.dataset.shelf]};
 else if(tNode)drag={tab:+tNode.dataset.tab,pane:+tNode.closest('.pane').dataset.pane};
 else if(editing&&tool)drag={tool:+tool.dataset.index};
 else return;
 e.dataTransfer.effectAllowed='copyMove';e.dataTransfer.setData('text/plain','XFM demo')
});
function dropTarget(el){
 if(!drag||!win().contains(el))return null;
 if(drag.ids)return el.closest('[data-target]');
 if(drag.tab!=null)return el.closest('[data-tab],.tabs');
 if(drag.tool!=null)return el.closest('.tool,.toolrow')
}
function unmark(){$$('.dropmark').forEach(x=>x.classList.remove('dropmark'))}
document.addEventListener('dragover',e=>{
 if(!win().contains(e.target))return;
 e.preventDefault();const target=dropTarget(e.target);
 e.dataTransfer.dropEffect=!target?'none':drag.ids&&!e.shiftKey?'copy':'move';
 if(!target?.classList.contains('dropmark')){unmark();target?.classList.add('dropmark')}
});
document.addEventListener('dragleave',e=>{if(!win().contains(e.relatedTarget))unmark()});
document.addEventListener('dragend',()=>{unmark();drag=null});
document.addEventListener('drop',e=>{
 const el=e.target;if(!win().contains(el))return;
 e.preventDefault();unmark();const dest=dropTarget(el);if(!dest)return;
 const d=drag;drag=null;
 if(d.ids){const to=dest.dataset.target;if(to==='shelf')collect(d.ids);else transfer(d.ids,to,e.shiftKey);return}
 const after=e.clientX>dest.getBoundingClientRect().left+dest.offsetWidth/2;
 if(d.tab!=null){
  const i=+dest.closest('.pane').dataset.pane,from=P[d.pane],to=P[i],moved=from.tabs[d.tab];
  if(!moved||moved.locked||from!==to&&from.tabs.length===1)return say(t('不能移动此标签','Cannot move this tab'));
  let j=dest.dataset.tab==null?to.tabs.length:+dest.dataset.tab+Number(after);
  from.tabs.splice(d.tab,1);if(from===to&&d.tab<j)j--;if(from.i>=from.tabs.length||from.i>d.tab)from.i--;
  to.tabs.splice(j,0,moved);to.i=j;active=i
 }else{
 let j=dest.dataset.index==null?toolset.length:+dest.dataset.index+Number(after);
 const k=toolset.splice(d.tool,1)[0];toolset.splice(d.tool<j?j-1:j,0,k)
 }
 render()
});
document.addEventListener('pointerdown',e=>{
 const el=e.target.closest('.split');if(!el)return;e.preventDefault();el.setPointerCapture(e.pointerId);
 el.onpointermove=ev=>{if(!el.hasPointerCapture(ev.pointerId))return;const b=el.parentNode.getBoundingClientRect(),v=layout==='dual'?(ev.clientX-b.left)/b.width:(ev.clientY-b.top)/b.height;win().style.setProperty('--split',Math.max(25,Math.min(75,v*100))+'%')};
 el.onlostpointercapture=()=>el.onpointermove=null
});
const compact=matchMedia('(max-width:720px)');
compact.addEventListener('change',()=>{
 if(layout!=='single')layout=compact.matches?'stacked':'dual';
 if(compact.matches)side=false;
 if($('.desk')&&!dialog)render()
});
window.addEventListener('resize',()=>{$$('.tabs',win()).forEach(adjustTabs)});
resetDemo();
if(location.hash)requestAnimationFrame(()=>document.getElementById(location.hash.slice(1))?.scrollIntoView())
