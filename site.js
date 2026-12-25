"use strict";
const $=(s,p=document)=>p.querySelector(s), $$=(s,p=document)=>Array.from(p.querySelectorAll(s));
const esc=v=>String(v).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const getPref=k=>{try{return localStorage.getItem('xfm.site.'+k)}catch{}};
const savePref=(k,v)=>{try{localStorage.setItem('xfm.site.'+k,v)}catch{}};
let en=getPref('language')==='en',dark=getPref('theme')==='dark';
const t=(zh,eng)=>en?eng:zh;
const repo='https://github.com/Mr-ByeBye/XFM';
const paths={
 globe:'<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>',
 sun:'<circle cx="12" cy="12" r="4"/><path d="M12 1v3m0 16v3M1 12h3m16 0h3M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2"/>',
 moon:'<path d="M20.8 14A9 9 0 0 1 10 3.2 9 9 0 1 0 20.8 14Z"/>',
 arrow:'<path d="M6 18 18 6M7 6h11v11"/>',next:'<path d="m9 6 6 6-6 6"/>',down:'<path d="m6 9 6 6 6-6"/>',
 reset:'<path d="M3 4v6h6M3 10a9 9 0 1 1 1 7"/>', expand:'<path d="M3 9V3h6m6 0h6v6m0 6v6h-6m-6 0H3v-6"/>',
 shrink:'<path d="M9 3v6H3m12-6v6h6m0 6h-6v6M9 21v-6H3"/>',
 pointer:'<path d="M4 3l16 8-7 2-3 7Z"/>', close:'<path d="m6 6 12 12M18 6 6 18"/>',
 menu:'<path d="M3 6h18M3 12h18M3 18h18"/>',check:'<path d="m4 12 5 5L20 6"/>',
 win:'<path stroke="none" fill="currentColor" d="M2 3.8 10.4 2.6v8.7H2zm9.6-1.4L22 1v10.3H11.6zM2 12.5h8.4v8.8L2 20zm9.6 0H22V23l-10.4-1.5Z"/>',
 apple:'<path stroke="none" fill="currentColor" d="M17.1.6c.2 1.5-.5 3-1.4 4.1-1 1.1-2.4 1.8-3.8 1.7-.2-1.6.6-3 1.4-3.9C14.3 1.4 15.9.7 17.1.6ZM21 8.4c-.2.1-3.1 1.9-3.1 5.2 0 3.7 3.4 5 3.5 5.1-.3 1-1 2.4-2 3.7-1.1 1.4-2.1 1.8-3.3 1.4-1.4-.5-2.1-1-3.8-1-1.6 0-2.6.9-3.9 1-1.4.1-2.4-1-3.3-2.2C2.6 18 1 12 3.4 8.7a5.9 5.9 0 0 1 5-2.6c1.5 0 3 1 4 1 1 0 2.9-1.3 4.8-1.1A5.6 5.6 0 0 1 21 8.4Z" transform="translate(0 -.4) scale(.97)"/>',
 github:'<path fill="currentColor" stroke="none" d="M12 .7a11.6 11.6 0 0 0-3.67 22.6c.58.11.8-.25.8-.56v-2.18c-3.24.7-3.93-1.38-3.93-1.38-.52-1.34-1.29-1.7-1.29-1.7-1.06-.72.08-.71.08-.71 1.16.08 1.78 1.2 1.78 1.2 1.04 1.8 2.74 1.28 3.4.98.1-.76.4-1.28.73-1.57-2.59-.29-5.31-1.29-5.31-5.74 0-1.27.46-2.3 1.2-3.12-.12-.29-.52-1.47.12-3.08 0 0 .98-.31 3.2 1.19a11.2 11.2 0 0 1 5.82 0c2.23-1.51 3.2-1.19 3.2-1.19.65 1.61.25 2.79.13 3.08a4.5 4.5 0 0 1 1.2 3.12c0 4.46-2.73 5.44-5.33 5.73.43.36.8 1.07.8 2.16v3.21c0 .31.21.68.81.56A11.6 11.6 0 0 0 12 .7Z"/>'
};
const svg=(name,n=17)=>`<svg width="${n}" height="${n}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths[name]}</svg>`;
const icon=(name,n=16)=>`<img class="glyph" draggable="false" width="${n}" height="${n}" alt="" src="icons/${name}.svg">`;
function theme(){
 document.documentElement.dataset.theme=dark?'dark':'light';
 const b=$('#theme'); if(b){b.innerHTML=svg(dark?'moon':'sun',20);b.title=b.ariaLabel=dark?t('浅色模式','Light mode'):t('深色模式','Dark mode')}
}
function switchTheme(){dark=!dark;savePref('theme',dark?'dark':'light');theme();render()}
function switchLang(){en=!en;savePref('language',en?'en':'zh');page();render()}
const brand=`<a href="#top" class="brand">${icon('xfm',36)}XFM</a>`;
let releases=cachedReleases;
function downloadLink(a){return a?.browser_download_url?.startsWith(repo+'/releases/download/')?esc(a.browser_download_url):repo+'/releases'}
function downloads(){
 let r=releases[0];
 $('#version').innerHTML=`<i></i>${esc(r.tag_name)} ${t('正式版','Latest release')} ${svg('next',13)}`;
 $('#downloads').innerHTML=['win','apple'].map((os,i)=>{
 const a=r.assets.find(x=>x.name.endsWith(i?'macOS-arm64.dmg':'Windows-x64.zip'));
 return `<a class="download ${os}" href="${downloadLink(a)}" title="${esc(a?.name||'Releases')}">${svg(os,21)}${i?t('下载 macOS 版','Get for macOS'):t('下载 Windows 版','Get for Windows')}</a>`
 }).join('');
}
function noteText(s){
 return s.replace(/本预览版/g,'本版本').replace(/预览版/g,'版本').replace(/macOS preview/gi,'macOS build').replace(/this preview/gi,'This build').replace(/[，、]/g,', ').replace(/。/g,'. ').replace(/[“”]/g,'"').replace(/：/g,': ').replace(/（/g,'(').replace(/）/g,')').trim().replace(/[.,:;!?]+$/,'')
}
function notes(r){
 const raw=r.body.replace(/\r/g,'').split(/\n---/)[0].split(/^### What's new/im);
 let part=raw.length===2?raw[en?1:0]:en?raw[0]:t('- 支持 Windows x64 和 Apple 芯片 Mac, 提供多语言界面及在线更新.','');
 const groups=part.split(/^#### /m);
 return groups.map((group,i)=>{
  const lines=group.trim().split('\n');
  const title=i?'<h3>'+esc(noteText(lines.shift()))+'</h3>':'';
  const items=lines.filter(x=>x.startsWith('- ')).map(x=>'<li>'+esc(noteText(x.slice(2).replace(/\[([^\]]+)\]\([^)]+\)/g,'$1'))).replace(/\*\*(.+?)\*\*/g,'<b>$1</b>').replace(/`/g,'')+'</li>').join('');
  let shot=''
  if(r.tag_name==='v2026122315'){
   const k=en?['','network','clouds','home'][i]:['','network','','clouds','home'][i]
   if(k){
    const alt={network:t('网络位置与存储连接','Network locations and connections'),clouds:t('侧边栏中的 iCloud Drive, Google Drive 和阿里云盘','Cloud drives in the sidebar'),home:t('首页中的目录组合, 工作区和最近文件','Folder pairs, workspaces and recent files on Home')}[k]
    const path='art/xfm-2315-'+k+'.png'
    shot='<a class="release-shot" href="'+path+'" target="_blank" rel="noopener"><img loading="lazy" src="'+path+'" alt="'+alt+'"></a>'
   }
  }
  return items?title+'<ul>'+items+'</ul>'+shot:''
 }).join('')
}
function historyView(){
 $('#log').innerHTML=releases.map((r,i)=>`<details ${i?'':'open'}><summary>${esc(r.tag_name)} ${i?'':`<em>${t('最新版','Latest')}</em>`}<span>${r.tag_name.slice(1,5)}-${r.tag_name.slice(5,7)}-${r.tag_name.slice(7,9)}</span>${svg('down')}</summary>
 ${notes(r)}<div class="files">${r.assets.filter(a=>/\.(zip|dmg)$|^SHA256SUMS\.txt$/.test(a.name)).map(a=>`<a href="${downloadLink(a)}" title="${esc(a.name+' '+(a.digest||''))}">${a.name.endsWith('.zip')?'Windows x64':a.name.endsWith('.dmg')?'macOS ARM64':'SHA256SUMS'} ${a.size>1024?' · '+(a.size/1048576).toFixed(1)+' MB':''} ${svg('arrow',13)}</a>`).join('')}</div></details>`).join('');
}
async function checkReleases(){
 if(location.protocol==='file:')return;
 try{
 let response=await fetch('https://api.github.com/repos/Mr-ByeBye/XFM/releases?per_page=30',{signal:AbortSignal.timeout(6500)});
 if(!response.ok)return;
 const rows=(await response.json()).filter(r=>!r.draft&&(!r.prerelease||r.tag_name<'v2026122315')&&/^v\d{10}$/.test(r.tag_name)&&typeof r.body==='string'&&['Windows-x64.zip','macOS-arm64.dmg','SHA256SUMS.txt'].every(s=>r.assets.some(a=>a.name.endsWith(s)&&a.browser_download_url.startsWith(repo+'/releases/download/'+r.tag_name+'/')))).sort((a,b)=>b.tag_name.localeCompare(a.tag_name));
 if(rows.length&&rows[0].tag_name>=releases[0].tag_name){releases=rows;downloads();historyView()}
 }catch{/* Use the packaged release list offline. */}
}
function page(){
 document.documentElement.lang=en?'en':'zh-CN';
 document.title='XFM · '+t('原生双栏文件管理器','Native dual-pane file manager');
 const nav=[['try',t('在线体验','Live demo')],['features',t('功能特色','Features')],['releases',t('更新日志','Releases')],['faq',t('常见问题','FAQ')]];
 const features=[
 ['dual',t('双栏与工作区','Panes & workspaces'),t('左右或上下同步浏览, 比较两栏文件差异. 把常用的标签组合保存为工作区','Link panes, compare folders side by side or stacked, and save tabs as a workspace'),'workspace'],
 ['tree',t('树形文件列表','Expandable folders'),t('在原地展开多层目录, 直接把另一栏的文件拖进子文件夹.','Expand nested folders in place and drag files straight into a subfolder.'),'tree'],
 ['search',t('快速搜索','Fast search'),t('按名称, 拼音, 日期和大小组合搜索, 也可在本地文件中查找内容','Combine names, pinyin, dates and sizes, or search inside local files'),'search'],
 ['collection',t('文件驿站','File Shelf'),t('从不同目录收集文件, 再一起拖到目标位置. 清空驿站不会删除原件.','Collect files from multiple folders and drop them together. Clearing the shelf keeps originals safe.'),'shelf'],
 ['image',t('固定窗格与快速预览','Docked and quick previews'),t('按空格预览图片与文档, 查看照片 EXIF, 音视频 MediaInfo. Mac 可选系统 Quick Look','Preview documents, photo EXIF and audio or video MediaInfo. Choose Quick Look on Mac'),'preview'],
 ['settings',t('自定义工具栏','Custom toolbar'),t('拖动按钮调整顺序, 插入分隔线和弹性间隔, 排成适合你的布局.','Reorder actions, insert dividers and add flexible space to arrange the toolbar your way.'),'edit']];
 const faq=[
 [t('为什么 EPUB 只显示封面? 以后还能完整阅读吗?','Why does XFM only show EPUB covers? Will full reading return?'),t('XFM 希望让每天找文件, 确认内容和整理文件更快. 浏览书库时, 看封面就能快速辨认一本书. 完整阅读需要目录, 排版和书签等一整套功能. 为了让主程序保持轻巧, 这类专门功能以后可能通过可选插件或扩展回归, 由需要的人自行安装. 目前没有确定的时间表','XFM focuses on finding, checking and organizing files quickly. A cover helps you identify a book at a glance. A full reader also needs navigation, typesetting and bookmarks. To keep XFM small and simple, specialized features such as full EPUB reading may return as optional plugins or extensions. There is no set timeline.')],
 [t('如何修改远程文件权限?','How do I change remote file permissions?'),t('在 FTP, FTPS 或 SFTP 目录中选中文件或文件夹, 右键设置权限. 可以直接输入 0644 或 0755. 默认只修改选中项. 要查看当前权限, 请右击详情列表表头, 选择显示权限列. FTP 和 FTPS 需要服务器支持 SITE CHMOD','Select files or folders over FTP, FTPS or SFTP and right-click to edit permissions. Enter a mode such as 0644 or 0755. Only selected items change by default. Right-click the details header to show permissions. FTP and FTPS require SITE CHMOD support.')],
 [t('如何添加 S3 或 R2 存储?','How do I connect to S3 or R2?'),t('打开网络位置, 选择 S3 兼容. 桶名和前缀都留空时需要列桶权限. 如果只有单桶权限, 填写该桶名称即可直连','Open Network locations and select S3 compatible. Leave the bucket and prefix blank if you can list buckets, or enter a specific bucket for direct access')],
 [t('本地编辑会同步到远程服务器吗?','Do local edits sync back to the server?'),t('通过本地应用打开的远程缓存副本需要手动上传. 远程删除不经过本地回收站','Upload edited remote cache copies manually. Remote deletions bypass the local recycle bin')],
 [t('XFM Copy Engine 怎么加快文件复制?','How does XFM Copy Engine speed up copies?'),t('我为 XFM 写了这套复制引擎, 根据磁盘条件和文件大小安排读写. 小文件分批复制, 大文件按条件分段传输, Mac 上支持文件克隆时优先尝试同卷克隆. 我手边没有本地机械硬盘 (HDD), 还需要更多 HDD 实测数据','I built XFM Copy Engine to batch small files, split larger transfers when appropriate and use same-volume cloning on supported Macs. I don\'t have a local HDD, so hard drive performance still needs more testing')],
 [t('Windows 版的配置保存在哪里?','Where does Windows store my settings?'),t('新用户默认保存在 %LOCALAPPDATA%\\XFM. 如果程序旁的 config 目录已有会话, 备份或启动密码, 就会继续使用便携模式. 在设置 > 系统集成 > 配置存储中可以双向迁移','New installations use %LOCALAPPDATA%\\XFM. Existing portable profiles in the config folder are recognized. Switch modes under Settings > System Integration')],
 [t('XFM 可以撤销哪些操作?','Which file operations can I undo?'),t('每个窗口保留最近 32 批操作. 记录完整时可撤销新建, 复制, 改名, 移动和回收. 永久删除和被覆盖的旧内容无法依靠撤销恢复, 重要文件请先备份','Each window keeps up to 32 batches. With complete records you can undo creation, copying, renaming, moving and recycling. Back up important files first. Undo cannot recover permanent deletions or overwritten data')],
 [t('怎样复制原始照片?','How do I copy the original photo?'),t('在桌面版的图片瀑布流中右键选择“复制图片文件”, 粘贴后保留原有格式、大小和元数据. 要把画面粘贴到绘图软件, 请选择“复制图像像素”.','In the desktop gallery, right-click a photo and choose Copy image file to preserve its format, size and metadata. Choose Copy image pixels to paste into a drawing app.')],
 [t('如何在 Windows 上浏览手机和平板?','Can I browse a phone or tablet on Windows?'),t('使用支持数据传输的 USB 线, 解锁设备并允许文件传输. 在侧边栏的便携设备组打开设备, 可在 XFM 内预览和双向拖放文件. 设备上的删除是永久删除.','Connect a compatible device with a USB data cable, unlock it and allow file transfer. Open it under Portable devices to preview and drag files between panes in XFM. Deleting a file on the device is permanent.')],
 [t('XFM 免费吗?','Is XFM free?'),t('XFM 免费使用, 无需注册或登录. 可通过 GitHub Issues 反馈问题.','XFM is free to use. No account is required. You can send feedback via GitHub Issues.')],
 [t('如何安装 Windows 版和 Mac 版?','How do I install XFM?'),t('Windows x64 用户请将 ZIP 完整解压到可写目录, 再打开 XFM.exe. Apple 芯片 Mac 用户请打开 DMG, 将 XFM 拖到应用程序目录. Mac 版使用本地签名, 暂未经过 Apple 公证, 请从官方 Releases 下载并核对 SHA-256.','On Windows x64, extract the ZIP to a writable folder and open XFM.exe. On Apple silicon, open the DMG and drag XFM to Applications. The Mac build is locally signed and not notarized by Apple. Download it from the official Releases page and verify its SHA-256.')],
 [t('网页演示会访问我的文件吗?','Can the demo see my files?'),t('不会. 窗口使用虚拟目录和示例文件, 搜索和文件操作只在当前页面内生效. 刷新页面或重置演示即可还原.','No. The demo uses sample files. Search and file operations run inside the page. Reload or reset the demo to undo all changes.')],
 [t('如何更新到新版本?','How do I update?'),t('可在设置 > 关于 XFM 中手动检查更新, 也可以关闭启动检查或开启完全自动更新. 完全自动更新默认关闭. 开启后, Windows 在下次启动时安装, macOS 在退出时替换可写的 XFM.app. 旧版无法更新时请手动下载','Check in Settings > About XFM. You can disable startup checks or enable fully automatic updates. Automatic installation is off by default. When enabled, Windows installs on the next launch and macOS replaces a writable XFM.app on quit. Download manually if an older version cannot update')]];
 $('#site').innerHTML=`<header id="top"><div class="wrap head">${brand}<nav>${nav.map(([a,b])=>`<a href="#${a}">${b}</a>`).join('')}</nav>
 <div class="preferences"><button id="lang" onclick="switchLang()">${svg('globe',18)} ${en?'中文':'EN'}</button><button id="theme" onclick="switchTheme()"></button><a href="${repo}" aria-label="GitHub" target="_blank" rel="noopener">${svg('github',22)}</a><button class="mobileMenu" aria-label="Menu" onclick="$('nav').classList.toggle('show')">${svg('menu',21)}</button></div></div></header>
 <main><div class="intro"><div class="grid"></div><div class="hero wrap">
 <div class="deco left"><img alt="" src="art/folder.svg"><i></i><i></i></div><div class="deco right"><img alt="" src="art/photos.svg"><i></i><i></i></div>
 <a href="#releases" id="version"></a>
 <h1>${t('文件管理, <span>随心所欲</span>','Your files, <span>your way.</span>')}</h1>
 <p>${t('为 Windows 和 macOS 打造的轻量级原生双栏文件管理器','A lightweight, native dual-pane file manager for Windows and macOS.')}</p>
 <div id="downloads"></div>
 <div class="traits">${[t('免费使用','Free to use'),t('无广告','Ad-free'),t('无需登录','No account'),t('本地优先','Local-first')].map(x=>`<span>${x}</span>`).join('')}</div>
 <aside class="early-note">
 <strong>${t('网络存储与自定义首页','Network storage and a customizable Home')}</strong>
 <div>${t('把本地目录与云端存储保存为一组, 从首页打开双栏, 拖放文件即可传输','Pair a local folder with cloud storage, open both panes from Home and drag files to transfer them')}</div>
 <a href="#releases">${t('查看截图和更新内容','See screenshots and release notes')} ${svg('next',13)}</a>
 </aside></div>
 <section class="wrap" id="try"><div class="demoBar"><b>${svg('pointer',18)}${t('交互演示','Live demo')}</b><span>${t('试试拖放文件, 或选中文件按空格预览','Drag files or press Space to preview a selection')}</span>
 <button onclick="resetDemo()">${svg('reset',15)}${t('重置','Reset')}</button><button id="zoom" onclick="zoomDemo()"></button></div>
 <div id="window" tabindex="0" role="region" aria-label="XFM ${t('交互演示','interactive demo')}"></div></section></div>
 <section class="wrap section" id="features"><h2>${t('功能特色','Explore XFM')}</h2><div class="features">${features.map(([i,a,b,k])=>`<button onclick="example('${k}')">${icon(i,31)}<strong>${a}${svg('arrow',18)}</strong><span>${b}</span></button>`).join('')}</div></section>
 <section class="wrap metrics"><div><strong>100,000</strong>${t('个文件, 同一个目录','files in one directory')}</div>
 <div><strong>99-102 ms</strong>${t('目录读取就绪','until directory ready')}</div>
 <div><strong>254 ms</strong>${t('复制 2,000 个 4 KiB 文件','to copy 2,000 files of 4 KiB each')}</div>
 <small>${t('XFM v2026122031 / Mac mini M4, 16 GB, 本地 SSD / 目录预读开启, 10 万个空文件两轮就绪时间, 不含启动. 复制为三轮中位数, HDD 性能待实测','XFM v2026122031 / Mac mini M4, 16 GB, local SSD / Two directory runs with prefetch and 100,000 empty files, excluding startup. Median of three copies. HDD testing pending')}</small></section>
 <section class="wrap section narrow" id="releases"><h2>${t('更新日志','Release notes')}</h2><div id="log"></div></section>
 <section class="wrap section narrow" id="faq"><h2>${t('常见问题','Frequently asked questions')}</h2>${faq.map(([a,b])=>`<details><summary>${a}${svg('down')}</summary><p>${b}</p></details>`).join('')}</section></main>
 <footer><div class="wrap">${brand}<span>Mobius © <a href="https://mrx.la">mrx.la</a></span><a href="${repo}/issues">${t('反馈问题','Feedback')}</a><a href="${repo}">GitHub ${svg('arrow',14)}</a></div></footer>`;
 theme();downloads();historyView();
 $$('nav a').forEach(a=>a.onclick=()=>$('nav').classList.remove('show'))
}
page();checkReleases()
