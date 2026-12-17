// Small, local vector wallpapers for the sample files.
const art = (() => {
  const themes = [
    ['4185ce','d9f3ff','fdeba9','79abc6','386aa1','12446d','0f304c','52c2db'],
    ['f58278','ffe5ac','fff4b4','ef9573','dc604a','873753','402143','ffb469'],
    ['338ea4','eaf8d0','fff9cb','86bba7','458e80','216361','0a3e48','6ed2bc'],
    ['383b99','ffb0cc','fff1cd','bb88cf','7458b4','35367e','171e49','ff9fb7'],
    ['39a4ed','b7eeff','fff8cd','60abcc','3c92b6','19628e','094473','54e7da'],
    ['2f376a','fcb18a','fff2cc','df877c','ad5266','714365','2b2957','ffa678'],
    ['183978','99ccf5','ffebc7','7f9bc9','5d76ae','33518b','152856','66a4df'],
    ['0e234b','5df6ce','f0ffff','488eaa','326395','153d61','0b1c38','59e1dc']
  ];
  return themes.map((c,i)=>{
    let seed=381+i*739,rand=()=> (seed=seed*16807%2147483647)/2147483647;
    const path=(p,j)=>`<path d="${p}" fill="#${c[j]}"/>`;
    const range=(lo,hi)=>lo+rand()*(hi-lo);
    const x=[408,320,430,185,390,175,320,445][i], y=i==1?158:100;
    let s=`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 400"><defs><linearGradient id="s" x2="0" y2="1"><stop stop-color="#${c[0]}"/><stop offset=".67" stop-color="#${c[1]}"/></linearGradient><linearGradient id="l" x2=".1" y2="1"><stop stop-color="#${c[7]}"/><stop offset="1" stop-color="#${c[5]}"/></linearGradient></defs><rect width="600" height="400" fill="url(#s)"/><circle cx="${x}" cy="${y}" r="${i==1?64:37}" fill="#${c[2]}"/>`;
    if(i===7||i===3) for(let j=0;j<65;j++)s+=`<circle fill="white" cx="${rand()*600}" cy="${rand()*145}" r="${rand()*1.8}"/>`;
    else for(let j=0;j<19;j++)s+=`<ellipse fill="#fff" opacity=".22" cx="${rand()*600}" cy="${rand()*110+28}" rx="${rand()*68}" ry="${rand()*4}"/>`;
    const alpine=i==0||i==6;
    if(alpine)for(let [cx,cy,size] of [[420,130,135],[310,90,190],[203,44,190],[50,130,130]]){
      s+=path(`M${cx-size} 266 L${cx-38} ${cy+39}l18 -9 20 -30 45 52 22 12 ${size-67} ${202-cy}Z`,4);
      s+=path(`M${cx} ${cy}l45 52 22 12 ${size-67} ${202-cy}H${cx-27}l48 -99 -28 -33 16 -35Z`,5);
      s+=`<path fill="#f8feff" d="M${cx} ${cy}l45 52 22 12 18 31 -57 -44 8 33 -35 -60 -22 41 4 -19 -59 50 38 -57 18 -9Z"/>`;
    }
    for(let k=0;k<3;k++){
      let h=range(150,215)+k*20,p='M-10 410';
      for(let j=-10;j<=622;j+=10){
        h=Math.max(100,Math.min(253,h+range(-10,10)));
        const high=Math.cos(j/115+k*3+i)*28+Math.sin(j/68)*17;
        p+=` L${j} ${Math.round((alpine?210+k*28:h*.7+55+k*26)+high)}`;
      }
      s+=path(p+'V410Z',k+3);
    }
    if(i!==2&&i!==6){
      s+='<path d="M0 265H600V400H0Z" fill="url(#l)"/>';
      for(let j=0;j<150;j++)s+=`<rect x="${j<55?rand()*600:x+range(-75,40)}" y="${range(265,400)}" width="${range(4,68)}" height="${range(1,3)}" fill="#${c[2]}" opacity="${range(.13,.6)}"/>`;
      if(i===4||i===1)s+='<path fill="#fff" d="M270 300l45 -76v76ZM321 239l23 61h-23Z"/><path fill="#1f3750" d="M262 304h92l-17 10h-58Z"/>';
    }
    for(let k=0;k<2;k++){
      const d=i===2||i===6?460:range(112,267);
      s+=`<g transform="${k?'translate(600 24) scale(-1 1)':'translate(0)'}">`+path(`M0 250Q${d*.4} 278 ${d} 389V420H0Z`,6);
      if(i!==1&&i!==4)for(let j=0;j<75;j++){
        const xx=rand()*d,yy=248+163*xx/d,scale=(1-xx/d*.9)*range(.25,1.3);
        s+=`<path fill="#${c[6]}" transform="translate(${xx} ${yy+14}) scale(${scale})" d="M0 -120L-11 -74L-5 -79L-18 -47L-10 -52L-24 0H24L10 -52L18 -47L5 -79L11 -74Z"/>`;
      }
      s+='</g>';
    }
    return 'data:image/svg+xml;charset=utf-8,'+encodeURIComponent(s+'</svg>').replaceAll("'",'%27');
  })
})();
