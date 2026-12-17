"use strict";
const win=()=>$('#window');
const btn=(k,display=icon(k),on=false,disabled=false,title=label(k))=>`<button type="button" data-act="${k}" title="${esc(title)}" aria-label="${esc(title)}" class="${on?'pressed':''}" ${disabled?'disabled':''}>${display}</button>`;
const textButton=(k,title=label(k),on=false,disabled=false)=>btn(k,esc(title),on,disabled,title);
const isOn=k=>layout===k||k==='sidebar'&&side||k==='hidden'&&hidden||k==='tree'&&tab().tree;
function blocked(k){
 const a=tab();
 return k==='back'&&!a.back.length||k==='forward'&&!a.next.length||k==='up'&&!fs[a.dir].parent||['rename','copy','cut','move','forwardCopy','trash','batch-rename','collect','preview'].includes(k)&&!a.sel.length||k==='paste'&&!clipboard?.ids.length
}
const symbol=k=>k==='forwardCopy'?'forward':k==='theme'?dark?'moon':'sun':k;
function toolbar(){
 let a=tab();
 const placeholder=searchMode===2?t('搜索所有磁盘','Search drives'):t('搜索 ','Search ')+nm(a.dir)+(searchMode===1?t(' 及子目录',' & subfolders'):'');
 return `<div class="toolrow ${settings.labels?'labels':''} ${editing?'editing':''}">${toolset.map((k,i)=>{
 const item=k==='|'?'<i class="sep"></i>':k==='~'?'<i class="stretch"></i>':k==='search'&&!editing?
 `<div class="searchbox">${icon('search',15)}<input id="query" maxlength="80" autocomplete="off" placeholder="${esc(placeholder)}" value="${esc(a.query)}" aria-label="${label('search')}">${a.query?btn('clear-search',svg('close',14),false,false,t('退出搜索','Clear search')):''}${btn('regex','.*',regex,false,t('正则表达式 (简化)','Simple regex'))}${btn('scope',svg('down',14),false,false,t('搜索范围','Search scope'))}</div>`:
 btn(k,icon(symbol(k),20)+(settings.labels?' '+label(k):''),isOn(k),!editing&&blocked(k));
 return `<div class="tool ${k==='~'?'space':k==='search'?'finder':''}" data-index="${i}" draggable="${editing}">${item}${editing?`<button data-act="remove-tool:${i}" title="${t('移除','Remove')}">×</button>`:''}</div>`
 }).join('')}${editing?`<div class="editline">${textButton('add-sep',t('+ 分隔线','+ Separator'))}${textButton('add-gap',t('+ 弹性间隔','+ Space'))}${textButton('add-tools',t('添加按钮','Add action'))}${textButton('reset-tools',label('reset'))}${textButton('done',label('done'),true)}</div>`:''}</div>`
}
function sidebar(){
 const section=(k,body,end='')=>`<section class="side-${k} ${settings.folded.includes(k)?'folded':''}"><div class="sideheading"><button data-act="fold:${k}">${svg(settings.folded.includes(k)?'next':'down',13)}${k==='shelf'?icon('collection'):''}${label(k)} ${k==='shelf'?shelf.length:''}</button>${end}</div><div class="sidekids">${body}</div></section>`;
 const link=(id,k)=>`<button data-act="go:${id}" data-target="${id}" class="sideLink ${id===tab().dir?'pressed':''}" title="${esc(address(id))}">${icon(k)}<span>${esc(nm(id))}</span></button>`;
 return `<aside> <div class="sideScroll">${section('favorites',settings.favorites.map(i=>link(i,'star')).join(''),btn('favorite',svg('next',12).replace(paths.next,'<path d="M12 2v20M2 12h20"/>'),false,false,t('收藏当前目录','Favorite current folder')))}
 ${section('places',['home','desktop','docs','download','pictures'].map((id,i)=>link(id,['home','desktop','document','download','image'][i])).join(''))}
 ${section('drives',children('root').map(id=>`<button data-act="go:${id}" data-target="${id}">${icon('disk',15)} ${nm(id)}\\<i><b style="width:${fs[id].width}%"></b></i><small>${fs[id].free} ${id==='Z'?'TiB':'GiB'}</small></button>`).join(''),`<small>${t('剩余','Free')}</small>`)}</div>
 <div data-target="shelf" class="shelf">${section('shelf',shelf.length?shelf.map(id=>`<div data-shelf="${id}" draggable="true" title="${esc(address(id))}">${fileIcon(id)}<span>${esc(nm(id))}</span>${btn('unshelf:'+id,svg('close',13),false,false,label('remove'))}</div>`).join(''):`<p>${t('拖入文件或粘贴内容<br>仅在本窗口保留','Drop files or paste here<br>This window only')}</p>`,btn('shelfPaste',icon('paste',14),false,!shelf.length))}
 <div class="shelfend">${t('清空不会删除原文件','Originals stay safe')}${textButton('clear',label('clear'),false,!shelf.length)}</div></div></aside>`
}
function tabs(p,i){
 let a=p.tabs[p.i];
 return `<div class="tabs ${settings.outlines} ${settings.follow?'follow':''}"><div class="tabscroll">${p.tabs.map((x,j)=>`<div class="tab ${p.i===j?'chosen':''} ${settings.close}" data-tab="${j}" data-target="${x.dir}" title="${esc(address(x.dir))}" draggable="true" tabindex="0"><i>${icon(x.locked?'lock':fs[x.dir].drive?'disk':'folder',15)}${p.tabs.length>1&&!x.locked&&settings.close==='hover'?btn('close:'+j,svg('close',13),false,false,label('close')):''}</i><span>${esc(nm(x.dir))}</span>${settings.close==='always'&&!x.locked?btn('close:'+j,svg('close',13),false,p.tabs.length===1,label('close')):''}</div>`).join('')}</div>
 ${settings.follow?btn('plus'):''}<div class="tabtools">${btn('tab-left',icon('tab-left',14))}${btn('tab-right',icon('tab-right',14))}${btn('tab-list',icon('tab-list',14))}${btn('tree',icon('tree',17),a.tree,!!a.query)}${!settings.follow?btn('plus'):''}</div></div>`
}
function breadcrumb(a){
 return `<div class="breadcrumb">${settings.nav?['back','forward','up','refresh'].map(k=>btn(k,icon(k,14),false,k==='back'?!a.back.length:k==='forward'?!a.next.length:k==='up'&&!fs[a.dir].parent)).join(''):''}
 <div class="crumbs" title="${esc(address(a.dir))}">${ancestors(a.dir).slice(a.dir==='root'?0:1).map((id,i)=>`${i?svg('next',12):''}<button data-act="go:${id}" data-target="${id}">${fileIcon(id,14)} ${esc(nm(id))}${fs[id].drive?'\\':''}</button>`).join('')}</div></div>`
}
function content(a){
 const grid=a.view==='grid',items=rows(a);
 const titles=[['name',t('名称','Name')],['size',t('大小','Size')],['type',t('类型','Type')],['when',t('修改时间','Modified')]];
 return `${grid?'':`<div class="colnames cols">${titles.map(([key,v])=>`<button data-act="sort:${key}">${v}${a.sort===key?`<b>${a.desc?' ↓':' ↑'}</b>`:''}</button>`).join('')}</div>`}
 <div class="listing ${grid?'tiles':'lines'}" data-target="${a.dir}">${items.map(([id,d])=>{
 const f=fs[id],sel=a.sel.includes(id),name=esc(nm(id));
 const thumb=f.art!=null?`<img class="thumb" draggable="false" src="${art[f.art]}" alt="">`:fileIcon(id,58);
 const tree=a.tree&&!grid&&!a.query;
 return `<div class="entry ${grid?'':'cols'} ${sel?'sel':''} ${clipboard?.cut&&clipboard.ids.includes(id)?'cut':''}" draggable="true" data-file="${id}" ${folder(id)?`data-target="${id}"`:''} title="${esc(address(id))}">
 ${grid?`<div class="tilethumb">${thumb}</div><span>${name}</span>`:`<div class="filename" style="padding-left:${tree?Math.min(7,d)*14+2:10}px">${tree?(folder(id)?btn('expand:'+id,svg(a.expanded.includes(id)?'down':'next',12),false,false,t('展开或折叠','Expand or collapse')):'<i></i>'):''}${fileIcon(id,15)}<span>${name}</span></div><span>${esc(f.size||'-')}</span><span>${esc(type(id))}</span><span>${esc(f.when)}</span>`}
 </div>`
 }).join('')||`<span class="empty">${a.query?t('没有匹配项','No matches'):t('空目录','Empty folder')}</span>`}</div>
 <div class="count">${items.length} ${t('项','items')} | ${t('已选','Selected')} ${a.sel.length} ${a.query?' · '+esc(a.query):''}</div>`
}
function panel(p,i){
 const a=p.tabs[p.i];
 return `<div data-pane="${i}" class="pane ${i===active?'active':''}">${tabs(p,i)}${breadcrumb(a)}<div class="results">${content(a)}</div></div>`
}
const paneEl=(i=active)=>$(`[data-pane="${i}"]`);
function adjustTabs(el){
 const sc=$('.tabscroll',el);if(!sc)return;
 const tools=$('.tabtools',el),w=Array.from(sc.children).reduce((n,c)=>n+c.getBoundingClientRect().width,0);
 el.classList.toggle('overflow',w+70>el.clientWidth+1);
 if(settings.follow)el.insertBefore($('[data-act="plus"]',el),el.classList.contains('overflow')?null:tools)
 const arrows=$$('[data-act^="tab-"]',tools);
 arrows[0].disabled=sc.scrollLeft<1;arrows[1].disabled=sc.scrollLeft+sc.clientWidth>=sc.scrollWidth-1
}
function zoomDemo(){
 zoomed=!zoomed;render();if(!zoomed)$('#try').scrollIntoView({block:'center'});win().focus({preventScroll:true})
}
function render(){
 const w=win(),wasInside=w.contains(document.activeElement),scroll=$('.sideScroll',w)?.scrollTop||0;
 $('#try').classList.toggle('zoom',zoomed);$('#zoom').innerHTML=svg(zoomed?'shrink':'expand',15)+(zoomed?t('退出放大','Exit'):t('放大体验','Expand'));
 const a=tab();w.className=layout;
 w.innerHTML=`<div class="titlebar">${icon('xfm',17)}<span>XFM</span>${textButton('file-menu',t('文件','File'))}${textButton('view-menu',t('视图','View'))}${textButton('go-menu',t('导航','Go'))}<span class="path">${esc(address(a.dir))}</span>
 <div>${btn('help','?',false,false,label('help'))}${btn('min','−',false,false,t('最小化','Minimize'))}${btn('max','□',false,false,t('最大化','Maximize'))}${btn('quit',svg('close',15),false,false,t('关闭演示','Close demo'))}</div></div>
 ${toolbar()}<div class="desk">${side?sidebar():''}<div class="panels">${layout==='single'?panel(P[active],active):panel(P[0],0)+'<div class="split"></div>'+panel(P[1],1)}</div></div>
 <div class="status">${btn('shelf',icon('collection',15),side)}<span>${a.sel.length===1?esc(nm(a.sel[0])+'　'+type(a.sel[0])+'　'+fs[a.sel[0]].size):''}</span>${textButton('layout',label(layout))}${textButton('theme',dark?t('深色','Dark'):t('浅色','Light'))}</div>
 <div class="toast" role="status"></div>`;
 if(side)$('.sideScroll',w).scrollTop=scroll;
 $$('.pane',w).forEach(el=>{
  const i=+el.dataset.pane,sc=$('.tabscroll',el),selected=$('.chosen',sc);
  adjustTabs(sc.parentNode);
  sc.scrollLeft=P[i].scroll||0;
  if(selected.offsetLeft<sc.scrollLeft)sc.scrollLeft=selected.offsetLeft;
  if(selected.offsetLeft+selected.offsetWidth>sc.scrollLeft+sc.clientWidth)sc.scrollLeft=selected.offsetLeft+selected.offsetWidth-sc.clientWidth;
  sc.onscroll=()=>{P[i].scroll=sc.scrollLeft;adjustTabs(sc.parentNode)};
  $('.listing',el).scrollTop=tab(i).scroll;$('.crumbs',el).scrollLeft=9999;
 });
 if(wasInside)w.focus({preventScroll:true});
 if(dialog)drawDialog();
}
function say(text){
 const toast=$('.toast',win());if(!toast)return;
 toast.textContent=text;toast.hidden=false;clearTimeout(noticeTimer);
 function dismiss(){noticeTimer=setTimeout(()=>toast.hidden=true,3000)}
 toast.onmouseenter=()=>clearTimeout(noticeTimer);toast.onmouseleave=dismiss;dismiss()
}
function showModal(title,body,ok,mode=''){
 dialog={title,body,ok,mode};drawDialog()
}
function drawDialog(){
 const {title,body,ok,mode}=dialog;
 $('.shade')?.remove();
 win().insertAdjacentHTML('beforeend',`<div class="shade"><form role="dialog" aria-label="${esc(title)}" class="dialog ${mode}"><div class="dialogTitle"><strong>${esc(title)}</strong>${btn('dismiss',svg('close'),false,false,t('关闭','Close'))}</div>
 <div class="dialogBody">${body}<div class="error"></div></div>
 ${ok?`<div class="dialogFoot">${textButton('dismiss',label('cancel'))}<button type="submit" class="primary">${t('确定','OK')}</button></div>`:''}</form></div>`);
 const form=$('.dialog');
 form.onsubmit=e=>{e.preventDefault();if(ok)ok(new FormData(form))};
 const field=$('input[type=text]',form);(field||$('button',form)).focus({preventScroll:true});field?.select()
}
function dismiss(){dialog=null;$('.shade')?.remove();win().focus({preventScroll:true})}
function ask(title,yes){showModal(title,t('仅影响当前演示中的文件','Only demo files will be affected'),()=>{dismiss();yes()})}
function promptName(title,value,fn){
 showModal(title,`<input type="text" name="name" required maxlength="80" value="${esc(value)}" aria-label="${esc(title)}">`,data=>{
 const str=String(data.get('name')).trim();if(!str||/[\\/:*?"<>|]/.test(str)||/^\.+$/.test(str))return $('.error').textContent=t('名称无效','Invalid name');
 const error=fn(str);if(error)return $('.error').textContent=error;
 dialog=null;render()
 })
}
function previewChildren(id){
 return children(id).map(i=>folder(i)
 ?`<details data-folder="${i}"><summary>${fileIcon(i)}${esc(nm(i))}</summary></details>`
 :`<button type="button" data-act="peek:${i}">${fileIcon(i)}${esc(nm(i))}<small>${esc(fs[i].size)}</small></button>`
 ).join('')||`<small>${t('空目录','Empty folder')}</small>`
}
function preview(id=tab().sel[0]){
 if(!fs[id])return;
 const f=fs[id],name=esc(nm(id));
 const body=f.art!=null?`<img src="${art[f.art]}" alt="${name}">`:f.logo?icon('xfm',158):folder(id)?`<div class="folderPreview">${previewChildren(id)}</div>`:
 f.kind==='sheet'?`<table><tr><th>${t('任务','Task')}</th><th>${t('状态','Status')}</th></tr>${['tree','search','workspace'].map(k=>`<tr><td>${label(k)}</td><td>✓ ${t('完成','Done')}</td></tr>`).join('')}</table>`:
 `<div class="paper">${fileIcon(id,42)}<h3>${name}</h3><p>${f.kind==='code'?esc(nm(id).endsWith('.json')?JSON.stringify({app:'XFM',layout,theme:dark?'dark':'light'},null,2):'<main>XFM</main>'):f.kind==='archive'?t('示例压缩包 · 设计素材 / 图标 / XFM.svg','Sample archive · Design assets / Icons / XFM.svg'):t('用 XFM 整理项目文件. 在左栏展开设计素材, 从右栏选择图片, 拖入展开的目录. 按空格关闭预览.','Organize your project with XFM. Expand Design assets on the left and drag an image into a subfolder. Press Space to close this preview.')}</p></div>`;
 showModal(nm(id)+' - '+label('preview'),`<div class="peek">${body}</div><div class="previewline">${esc(f.size||type(id))}${textButton('prev',t('上一项','Previous'))}${textButton('next',t('下一项','Next'))}</div>`,null,'preview');
 dialog.file=id
 if(folder(id))$('.folderPreview').addEventListener('toggle',e=>{
  const node=e.target;
  if(node.open&&node.children.length===1)node.insertAdjacentHTML('beforeend',previewChildren(node.dataset.folder))
 },true)
}
