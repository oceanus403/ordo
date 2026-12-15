// SPDX-License-Identifier: AGPL-3.0-only
// Executed by openpencil eval (Figma plugin API).
const P = {
  canvas:'#FAFAF9', rail:'#F4F3F0', paper:'#FFFFFF', line:'#E7E5E0',
  ink:'#18181B', muted:'#52525B', quiet:'#64646C', primary:'#1E3A5F', select:'#E7EDF4',
  sleep:'#4A6FA5', sleepBg:'#E9EFF8', meal:'#B87D3B', mealBg:'#F8EDDC',
  recovery:'#4D7C5F', recoveryBg:'#E6EFE8', leisure:'#A86454', leisureBg:'#F5E9E5',
  risk:'#B91C1C', riskBg:'#FAEAE8', fixed:'#67656B', fixedBg:'#EDECEF',
};
const font = (family, style='Regular') => ({family, style});
const sans = font('Liberation Sans'), bold = font('Liberation Sans','Bold');
for (const f of [sans,bold]) await figma.loadFontAsync(f);
const studio = figma.variables.createVariableCollection('Ordo / Light');
function rgb(hex) {
  const n = Number.parseInt(hex.slice(1),16);
  return {r:(n>>16)/255,g:((n>>8)&255)/255,b:(n&255)/255};
}
const swatches = Object.fromEntries(Object.entries(P).map(([key, hex]) => {
  const token = figma.variables.createVariable(key, studio, 'COLOR');
  token.setValueForMode(studio.defaultModeId, rgb(hex));
  return [key, token];
}));
const paint = (key, opacity=1) => figma.variables.setBoundVariableForPaint(
  {type:'SOLID', color:rgb(P[key]), opacity}, 'color', swatches[key],
);
const specs = {
  hero:[62,bold], title:[40,bold], section:[24,bold], sub:[17,bold], body:[15,sans],
  strong:[15,bold], detail:[13,sans], label:[12,bold], micro:[12,sans], clock:[15,sans],
  number:[32,sans], brand:[30,bold],
};
const styles = Object.fromEntries(Object.entries(specs).map(([name,[fontSize,fontName]]) => {
  const s = figma.createTextStyle();
  s.name = 'Ordo / ' + name;
  s.fontName = fontName;
  s.fontSize = fontSize;
  s.lineHeight = {unit:'PIXELS', value:Math.round(fontSize*1.13)};
  return [name,s];
}));
const first = figma.currentPage;
let page, root;
function sheet(name) { page=figma.createPage(); page.name=name; }
function frame(parent,name,x,y,w,h,fill=null) {
  const n=figma.createFrame(); parent.appendChild(n); n.name=name;
  n.x=x; n.y=y; n.resize(w,h); n.fills=fill?[paint(fill)]:[]; n.clipsContent=false;
  return n;
}
function screen(name,index=0) { root=frame(page,name,index*1504,0,1440,900,'canvas'); root.clipsContent=true; }
function rect(parent,name,x,y,w,h,fill,stroke=null,r=0,opacity=1) {
  const n=figma.createRectangle(); parent.appendChild(n); n.name=name; n.x=x; n.y=y; n.resize(w,h);
  n.fills=fill?[paint(fill,opacity)]:[]; n.strokes=stroke?[paint(stroke)]:[]; n.strokeAlign='INSIDE'; n.cornerRadius=r;
  return n;
}
function tx(parent,value,x,y,style='body',color='ink') {
  const n=figma.createText(); parent.appendChild(n); n.name=value;
  const [fontSize,fontName]=specs[style]; n.fontName=fontName; n.fontSize=fontSize;
  n.characters=value; n.textStyleId=styles[style].id; n.textAutoResize='WIDTH_AND_HEIGHT'; n.x=x; n.y=y; n.fills=[paint(color)];
  return n;
}
const hline=(p,x,y,w,c='line')=>rect(p,'Horizontal rule',x,y,w,1,c);
const vline=(p,x,y,h,c='line')=>rect(p,'Vertical rule',x,y,1,h,c);
const label=(p,s,x,y)=>tx(p,s,x,y,'label','muted');
const detail=(p,s,x,y)=>tx(p,s,x,y,'detail','muted');
const components=new Map();
function btn(p,s,x,y,w=120,mode='normal',master=false) {
  const key=s+'|'+mode+'|'+w;
  if (!master && components.has(key)) {
    const n=components.get(key).createInstance(); p.appendChild(n); n.x=x; n.y=y; return n;
  }
  const n=master?figma.createComponent():frame(p,'Action / '+s,x,y,w,36);
  if (master) { p.appendChild(n); n.name='Action / '+s; n.x=x; n.y=y; n.resize(w,36); n.fills=[]; components.set(key,n); }
  rect(n,'Action surface',0,0,w,36,mode==='primary'?'primary':mode==='selected'?'select':'paper',mode==='primary'?null:'line',4);
  const t=tx(n,s,12,9,'strong',mode==='primary'?'paper':'primary'); t.x=Math.round((w-t.width)/2);
  return n;
}
function badge(p,s,x,y,kind='primary',w=82) {
  const fills={primary:'select',sleep:'sleepBg',meal:'mealBg',recovery:'recoveryBg',leisure:'leisureBg',risk:'riskBg',fixed:'fixedBg'};
  rect(p,s+' tag',x,y,w,24,fills[kind],null,4); tx(p,s,x+8,y+5,'label',kind==='risk'?'risk':'ink');
}
function card(p,name,x,y,w,h,fill='paper') { const n=frame(p,name,x,y,w,h); rect(n,'Panel surface',0,0,w,h,fill,'line',8); return n; }
function field(p,title,value,x,y,w=300) {
  label(p,title,x,y); rect(p,title+' input',x,y+21,w,40,'paper','line',4); tx(p,value,x+12,y+33,'body');
}
function check(p,x,y,selected=false) {
  const n=frame(p,'Checkbox target',x-4,y-4,24,24);
  rect(n,'Indicator surface',4,4,16,16,selected?'primary':'paper',selected?'primary':'quiet',4);
  if(selected) tx(n,'✓',6,5,'label','paper');
}
function toggle(p,x,y,on=true) {
  rect(p,on?'Toggle on':'Toggle off',x,y,42,24,on?'primary':'line',null,12);
  rect(p,'Indicator surface',x+(on?20:4),y+4,16,16,'paper',null,8);
}
const nav = [['Today','01'],['Calendar','02'],['Tasks & projects','03'],['Routines & study','04'],['Settings','05']];
function chrome(active,path=null) {
  const r=frame(root,'Workspace navigation',0,0,220,900,'rail');
  vline(r,219,0,900); tx(r,'ordo',24,27,'brand','primary');
  tx(r,'PERSONAL WORKSPACE',24,86,'label','muted'); hline(r,24,111,172);
  nav.forEach(([name,number],i)=>{
    const y=127+i*45;
    if(name===active){ rect(r,'Selected destination',12,y,196,36,'select',null,4); rect(r,'Selection marker',12,y+8,2,20,'primary'); }
    tx(r,number,24,y+11,'micro',name===active?'primary':'quiet');
    tx(r,name,56,y+9,name===active?'strong':'body',name===active?'primary':'ink');
  });
  hline(r,24,792,172); tx(r,'●  On this device',24,811,'detail','muted');
  btn(r,'Quick actions  ⌘K',24,840,172);
  hline(root,220,63,1220);
  label(root,path??active,252,25); tx(root,'WEEK 41  /  5–11 OCT',1094,25,'micro','muted');
  btn(root,'Auto-schedule',1252,14,160,'primary');
}
function heading(title,sub,x=252,y=91) { tx(root,title,x,y,'title'); detail(root,sub,x,y+57); }
function callout(p,title,copy,x,y,w,kind='select') {
  const b=card(p,title,x,y,w,80,kind); tx(b,title,16,14,'strong'); detail(b,copy,16,44); return b;
}
function drawer(title,sub,x=1000) {
  const d=frame(root,title+' drawer',x,64,1440-x,836,'paper');
  vline(d,0,0,836); tx(d,title,28,25,'section'); detail(d,sub,28,63); btn(d,'Close',355,19,60);
  hline(d,0,97,1440-x); return d;
}
const categories = [
  ['Task','primary','select'],['Sleep','sleep','sleepBg'],['Meal','meal','mealBg'],
  ['Recovery','recovery','recoveryBg'],['Discretionary','leisure','leisureBg'],['Fixed meeting','fixed','fixedBg'],
];
function key(p,x,y,gap=102) {
  let off=0;
  for(const [name,ink] of categories){ rect(p,name+' key',x+off,y+3,8,8,ink,null,2); detail(p,name,x+off+14,y); off+=name==='Discretionary'?gap+26:gap; }
}
function block(p,title,sub,x,y,w,h,category=0,focused=false) {
  const [,ink,bg]=categories[category];
  rect(p,title+' block',x,y,w,h,bg,focused?'primary':null,4);
  rect(p,title+' category edge',x,y,3,h,ink);
  if(h>=15) tx(p,title,x+8,y+(h<22?1:5),'label','ink');
  if(sub && h>=36) tx(p,sub,x+8,y+22,'micro','muted');
}
function footer(p,s,x=252,y=862){ hline(p,x,y-13,Math.min(1100,1410-x)); detail(p,s,x,y); }

sheet('01-design-system'); screen('01-design-system');
rect(root,'Atelier cover',0,0,440,900,'primary');
tx(root,'ORDO / PRODUCT DESIGN',48,50,'label','paper');
tx(root,'A calmer',48,156,'hero','paper'); tx(root,'working day.',48,228,'hero','paper');
hline(root,48,340,336,'sleep');
tx(root,'Atelier',48,365,'section','paper');
tx(root,'A desktop field guide for planning',48,417,'body','paper');
tx(root,'work around a human day.',48,441,'body','paper');
tx(root,'01 / 07     •     DESIGN REVIEW',48,835,'micro','paper');
tx(root,'Design system',486,46,'title'); detail(root,'Warm paper, quiet rules, and one dominant action per surface.',488,105);
label(root,'01   COLOR / SEMANTIC SIGNAL',488,147);
const palette=[['canvas','Canvas'],['rail','Rail'],['line','Rule'],['ink','Ink'],['primary','Action'],['sleep','Sleep'],['meal','Meal'],['recovery','Recovery'],['leisure','Leisure'],['risk','Risk']];
palette.forEach(([key,name],i)=>{const x=488+i*91;rect(root,name+' swatch',x,175,74,39,key,'line',4);label(root,name,x,223);tx(root,P[key],x,242,'micro','muted');});
hline(root,488,279,896); label(root,'02   TYPOGRAPHY / PLAIN ZERO',488,300); label(root,'03   ACTIONS / STATES',934,300);
tx(root,'Plan the week',488,332,'title'); tx(root,'Focus & recovery',488,391,'section');
tx(root,'Regular text · 15 px',488,429,'body'); tx(root,'00:00  /  10:30  /  120 min',488,472,'number','primary');
detail(root,'Liberation Sans. Plain tabular digits with no interior marks.',488,521);
btn(root,'Auto-schedule',934,337,160,'primary',true); btn(root,'Quick actions  ⌘K',1106,337,172,'normal',true);
badge(root,'At risk',934,386,'risk',64); badge(root,'Committed',1008,386,'primary',94); toggle(root,1114,386,true); toggle(root,1166,386,false);
block(root,'Deep work','09:00–10:30',934,430,160,46,0); block(root,'Lunch','12:30–13:00',1106,430,172,46,2);
check(root,934,500); tx(root,'Outline the revised homepage',962,499,'strong'); tx(root,'45–75m',1260,499,'micro','muted'); hline(root,934,529,450);
hline(root,488,568,896); label(root,'04   SPACING / SHAPE',488,588); label(root,'05   RECOVERY / EMPTY / CONFLICT',934,588);
[4,8,12,16,24,32,48].forEach((val,i)=>{rect(root,'Spacing '+val,488+56*i,625,Math.max(4,val),8,'primary');tx(root,String(val),488+56*i,642,'micro','muted');});
detail(root,'1 px rules · 4 px controls · 8 px panels · 12 px switches',488,682);
detail(root,'Keyboard focus: accented outline; hover never carries meaning alone.',488,710);
label(root,'CIRCADIAN ALERTNESS',934,621); rect(root,'Gauge track',934,647,280,8,'line',null,4); rect(root,'Gauge value',934,647,207,8,'primary',null,4); tx(root,'74%',1232,638,'clock','primary');
detail(root,'Empty: show one concrete next step.',934,684); tx(root,'Conflict: explain what moved and protect fixed commitments.',934,712,'detail','risk');
footer(root,'Native OpenPencil tokens, type styles, actions and editable desktop frames.',488,855);

sheet('02-onboarding');
function setup(index) {
  screen(index?'02b-onboarding-guardrails':'02-onboarding',index);
  rect(root,'Setup rail',0,0,440,900,'primary');
  tx(root,'ordo',48,43,'brand','paper'); tx(root,'WORKSPACE SETUP',48,116,'label','paper');
  tx(root,'Find your',48,202,'hero','paper'); tx(root,'rhythm.',48,270,'hero','paper');
  tx(root,'Start with your energy, not an empty grid.',48,389,'body','paper');
  hline(root,48,445,344,'sleep');
  tx(root,'01   Your chronotype',48,472,'clock','paper'); tx(root,'02   Your guardrails',48,518,'clock','paper');
  tx(root,'●  Private and stored on this device',48,831,'detail','paper');
  const x=516,w=840;
  label(root,index?'STEP 2 OF 2':'STEP 1 OF 2',x,75);
  tx(root,index?'Protect the essentials':'When are you at your best?',x,121,'title');
  detail(root,index?'These bounds help Ordo keep rest on the calendar. Edit them anytime in Settings.':'Ordo uses this as a starting point for placing demanding work and recovery.',x,181);
  ['Early Bird','Balanced','Night Owl'].forEach((s,i)=>{
    const c=card(root,s,x+i*285,230,270,145,i===1?'select':'paper');
    check(c,18,19,i===1); tx(c,s,46,19,'sub'); label(c,['PEAK 09:00','PEAK 10:30','PEAK 14:30'][i],18,67);
    detail(c,['Wind down around 22:00','Wind down around 23:00','Wind down around 00:30'][i],18,104);
  });
  hline(root,x,421,w); label(root,'DAILY GUARDRAILS',x,448);
  field(root,'Sleep target','8 h 00 m',x,479,270);
  field(root,'Sustainable focus cap','120 min',x+285,479,270);
  callout(root,'Include sleep, meals and recovery','Plan the full 24-hour day rather than just working hours.',x,568,w,'paper'); toggle(root,x+w-66,588,true);
  hline(root,x,753,w);
  if(index) btn(root,'Back',x,785,92);
  btn(root,'Load sample week',index?x+110:x,785,166);
  btn(root,index?'Start with empty workspace':'Continue',1140,785,216,'primary');
  detail(root,'Sample data is editable and can be reset in Settings.',x,844);
}
setup(0); setup(1);

sheet('03-today-focus');
const timeline=[
  ['08:30','Morning review','Routine · 20 min',3,true],
  ['09:00','Portfolio direction','Portfolio refresh · 75 min',0,true],
  ['10:30','Draft interaction notes','Portfolio refresh · 45 min',0,false],
  ['11:30','Design group check-in','Fixed meeting · 30 min',5,false],
  ['12:30','Lunch','Protected · 30 min',2,false],
  ['13:15','Walk and reset','Recovery · 15 min',3,false],
];
function today(empty=false) {
  screen(empty?'03b-today-empty':'03-today-focus',Number(empty));
  chrome('Today'); heading('Monday, 5 October','Today & focus  /  Week 41');
  const x=252, w=856, side=1140;
  vline(root,side,64,836); rect(root,'Inspector background',side+1,64,299,836,'paper');
  if(empty){
    const c=card(root,'Empty workspace',x,216,w,282);
    label(c,'START HERE',28,28); tx(c,'Your day is open.',28,68,'section');
    detail(c,'Add a task or load the sample week. Then ask Ordo to build a schedule.',28,112);
    btn(c,'Create first task',28,168,170,'primary'); btn(c,'Load sample week',210,168,170);
    callout(root,'No suggestions yet','A gap suggestion appears when an available task fits before your next booking.',x,526,w,'paper');
  } else {
    const focus=card(root,'Active focus',x,195,w,119,'select');
    label(focus,'ACTIVE FOCUS   /   PORTFOLIO REFRESH',18,14); tx(focus,'Draft interaction notes',18,36,'section');
    detail(focus,'Session 2 of 3   ·   10:30–11:15',18,77);
    tx(focus,'24:08',w-302,18,'number','primary'); btn(focus,'Log progress',w-157,56,138,'primary');
    const gap=card(root,'Next up / protected gap',x,329,w,84);
    label(gap,'NEXT UP   /   GAP DISPATCH',18,13); tx(gap,'Review type scale',18,34,'sub');
    detail(gap,'Fits 20 minutes after your afternoon walk and before your next task.',18,58);
    btn(gap,'Use this gap',w-157,24,138);
    label(root,'TODAY’S TIMELINE',x,441); tx(root,'6 SESSIONS',1028,441,'micro','muted');
    timeline.forEach(([time,title,sub,cat,done],i)=>{
      const y=470+i*58; hline(root,x,y,w);
      if(i===2) rect(root,'Current session background',x,y+1,w,57,'select');
      tx(root,time,x+12,y+20,'clock',i===2?'primary':'muted');
      rect(root,title+' category',x+104,y+17,3,22,categories[cat][1],null,2);
      tx(root,title,x+121,y+11,'strong'); detail(root,sub,x+121,y+33);
      if(done) tx(root,'Done ✓',x+w-70,y+22,'detail','muted');
      if(i===2) badge(root,'In progress',x+w-102,y+18,'primary',88);
    });
    hline(root,x,818,w);
  }
  label(root,'DAY INSPECTOR',1161,101); tx(root,'Readiness',1161,130,'section');
  const metrics=[['Sleep debt',empty?'—':'35 min','vs. your target'],['Circadian alertness',empty?'—':'74%','Expected at 10:42'],['Duration bias',empty?'—':'1.08×','Observed vs. estimate']];
  for(const [i,[title,val,sub]] of metrics.entries()){
    const y=183+i*105; hline(root,1161,y,254); label(root,title,1161,y+13); tx(root,val,1161,y+34,'number','primary'); detail(root,sub,1161,y+74);
  }
  rect(root,'Readiness meter background',1298,337,112,8,'line',null,4);
  if(!empty) rect(root,'Readiness meter fill',1298,337,83,8,'primary',null,4);
  hline(root,1161,499,254); tx(root,'Quick replan',1161,523,'section');
  detail(root,'What changed?',1161,563); field(root,'Disruption','Add a fixed meeting',1161,593,250);
  field(root,'Window','Today · 14:00–14:45',1161,665,250);
  btn(root,'Review changes',1161,748,250,empty?'normal':'primary');
  detail(root,'Nothing moves until you confirm.',1161,803);
  footer(root,empty?'No plan yet.':'Last planned at 09:00 · Stored locally',252,865);
}
today(); today(true);

sheet('04-calendar-7day');
const days=['Mon 05','Tue 06','Wed 07','Thu 08','Fri 09','Sat 10','Sun 11'];
const weekData=[
  [[9,1.25,'Portfolio direction',0],[10.5,.75,'Draft notes',0],[11.5,.5,'Design group',5],[12.5,.5,'Lunch',2],[13.25,.25,'Walk',3],[14,1.5,'Build homepage',0],[15.5,.75,'Review type scale',0],[19,1.25,'Free time',4]],
  [[9,1.5,'Build homepage',0],[12,.75,'Lunch',2],[14,1.5,'Statistics',0],[18,1,'Free time',4]],
  [[8.5,1.5,'Writing block',0],[11,1,'1:1',5],[12.5,.75,'Lunch',2],[16,1,'Recovery',3]],
  [[9.5,1.5,'Build homepage',0],[12,.75,'Lunch',2],[14,1.5,'Statistics',0],[18.5,1.25,'Free time',4]],
  [[9,1.5,'Design review',5],[12.5,.75,'Lunch',2],[14,1.5,'Ship portfolio',0],[17,1,'Recovery',3]],
  [[9,1.5,'Reading group',5],[12,.75,'Lunch',2],[16,1.5,'Outdoors',4]],
  [[9.5,1.5,'Statistics',0],[12,.75,'Lunch',2],[17,1.5,'Free time',4]],
];
function calendar(inspect=false) {
  screen(inspect?'04b-calendar-inspector':'04-calendar-7day',+inspect);
  chrome('Calendar'); heading('5–11 October','Week view  /  Local time');
  const left=252, start=313, y0=245, end=inspect?977:1412, col=Math.floor((end-start)/7), zoom=inspect?33:25;
  const from=inspect?6:0, to=inspect?23:24;
  btn(root,'‹',252,190,32); btn(root,'Today',290,190,70); btn(root,'›',366,190,32);
  btn(root,'24 h',end-156,190,64,inspect?'normal':'selected'); btn(root,'Waking',end-86,190,86,inspect?'selected':'normal');
  rect(root,'Calendar grid',left,y0,end-left,(to-from)*zoom+38,'paper','line',4);
  days.forEach((day,i)=>{
    if(!i) rect(root,'Today day header',start,y0+1,col,37,'select');
    tx(root,day,start+i*col+8,y0+11,'micro',i===0?'primary':'muted');
    vline(root,start+i*col,y0,(to-from)*zoom+38);
  });
  for(let hour=from;hour<to;hour++) {
    const y=y0+38+(hour-from)*zoom; hline(root,left,y,end-left);
    if(inspect || hour%2===0) tx(root,String(hour).padStart(2,'0')+':00',left+8,y+5,'micro','muted');
  }
  for(const [i,day] of weekData.entries()){
    if(!inspect){
      block(root,'Sleep','00:00–07:00',start+i*col+3,y0+40,col-6,7*zoom-4,1);
      block(root,'Sleep','',start+i*col+3,y0+38+23*zoom,col-6,zoom-3,1);
    }
    for(const [hour,duration,title,cat] of day) {
      const t=inspect && title.length>12 ? ({'Portfolio direction':'Portfolio','Build homepage':'Homepage','Reading group':'Reading','Design review':'Review','Ship portfolio':'Ship portfolio','Draft notes':'Draft notes'}[title]??title) : title;
      block(root,t,(!inspect && duration>=1.5)?String(Math.floor(hour)).padStart(2,'0')+(hour%1?':30':':00'):'',start+i*col+3,Math.round(y0+39+(hour-from)*zoom),col-6,Math.round(duration*zoom)-1,cat,inspect&&i===0&&hour===10.5);
    }
  }
  const now=y0+38+Math.round((10.7-from)*zoom);
  rect(root,'Now label',left+2,now-10,57,20,'risk',null,4); tx(root,'10:42',left+9,now-6,'micro','paper'); hline(root,start,now,col,'risk');
  if(inspect){
    key(root,252,865,101);
    const d=drawer('Block inspector','Monday, 5 October · From your weekly plan');
    badge(d,'Task',28,127,'primary',48); tx(d,'Draft interaction notes',28,174,'section'); tx(d,'10:30–11:15',28,218,'number','primary');
    detail(d,'Portfolio refresh · 45 planned minutes',28,275);
    hline(d,28,316,384); label(d,'SESSION LOG',28,340);
    field(d,'Effective effort','45 min',28,371,182); field(d,'Extra time','0 min',226,371,184);
    btn(d,'Log progress',28,456,165,'primary'); btn(d,'Mark complete',207,456,165);
    callout(d,'Schedule impact','Extra time may move flexible work, not fixed meetings.',28,526,384);
  } else {
    key(root,680,157,106);
  }
}
calendar(); calendar(true);

sheet('05-tasks-projects');
const tasks = [
  ['Draft interaction notes','Portfolio refresh','30 / 45 / 75','Today 17:00','High','Committed','Direction'],
  ['Review type scale','Portfolio refresh','15 / 20 / 35','Today 18:00','Medium','Flexible','—'],
  ['Build homepage','Portfolio refresh','60 / 90 / 120','Fri 17:00','High','Committed','Draft notes'],
  ['Prepare discussion notes','Reading group','30 / 45 / 60','Thu 19:00','Medium','Flexible','—'],
  ['Collect references','Portfolio refresh','15 / 30 / 45','Fri 16:00','Low','Flexible','—'],
  ['Send reading prompts','Reading group','10 / 15 / 20','Fri 18:00','Low','Committed','Discussion'],
  ['Outline the revised homepage','Portfolio refresh','30 / 45 / 75','Done','Medium','Flexible','—'],
  ['Portfolio direction','Portfolio refresh','45 / 60 / 75','Done','High','Committed','—'],
];
function taskScreen(edit=false) {
  screen(edit?'05b-task-editor':'05-tasks-projects',+edit);
  chrome('Tasks & projects','Workspace / Tasks'); heading('Tasks & projects','6 open  /  2 completed  /  2 projects');
  btn(root,'New task',edit?845:1280,104,132,'primary');
  const nav=frame(root,'Project navigation',252,193,192,648,'rail');
  label(nav,'PROJECTS',14,17); btn(nav,'+',149,9,32);
  ['All tasks','Portfolio refresh','Reading group','No project'].forEach((name,i)=>{
    const y=62+i*43;
    if(!i) rect(nav,'Selected project',6,y,179,36,'select',null,4);
    rect(nav,name+' marker',14,y+14,8,8,['primary','sleep','recovery','fixed'][i],null,2);
    tx(nav,name,33,y+9,i===0?'strong':'body'); tx(nav,['8','5','3','0'][i],165,y+12,'micro','muted');
  });
  hline(nav,14,261,162); detail(nav,'Select a project to filter.',14,281);
  const x=467,w=edit?510:945;
  btn(root,'All',x,193,57,'selected'); btn(root,'Open',x+64,193,66); btn(root,'Completed',x+138,193,106);
  btn(root,'Filter',x+w-158,193,70); btn(root,'Sort',x+w-80,193,80);
  rect(root,'Column header',x,250,w,36,'rail','line',4);
  const cols=edit?[35,270,390]:[35,306,429,541,626,751,850];
  const heads=edit?['TASK','PERT (MIN)','DEADLINE']:['TASK / PROJECT','PERT (MIN)','DEADLINE','LOAD','PROTECTION','DEPENDS ON','SLACK'];
  heads.forEach((s,i)=>label(root,s,x+cols[i],262));
  for(const [i,row] of tasks.entries()){
    const [title,project,pert,due,load,protection,dep]=row,y=286+i*57;
    if(edit&&!i) rect(root,'Task being edited',x,y,w,57,'select');
    hline(root,x,y+56,w);
    check(root,x+8,y+20,i>=6); tx(root,title,x+35,y+10,'strong'); detail(root,project,x+35,y+32);
    tx(root,pert,x+cols[1],y+20,'micro','muted'); tx(root,due,x+cols[2],y+20,'micro',i===0?'risk':'muted');
    if(!edit){
      detail(root,load,x+cols[3],y+20); badge(root,protection,x+cols[4],y+16,protection==='Flexible'?'fixed':'primary',93);
      detail(root,dep,x+cols[5],y+20); tx(root,['25 min','2 h','1 d','2 d','3 d','4 d','—','—'][i],x+cols[6],y+20,'micro',i===0?'risk':'muted');
    }
  }
  footer(root,'Select a task to edit its estimate, deadline or dependencies.');
  if(edit) {
    const d=drawer('Edit task','Task details / Portfolio refresh');
    field(d,'Task name','Draft interaction notes',28,122,384);
    field(d,'Project','Portfolio refresh  ▾',28,204,384);
    label(d,'PERT ESTIMATE · MINUTES',28,299);
    field(d,'Optimistic','30',28,327,116); field(d,'Most likely','45',161,327,116); field(d,'Pessimistic','75',294,327,118);
    field(d,'Deadline','Mon 5 Oct · 17:00',28,415,188); field(d,'Deadline kind','Soft  ▾',234,415,178);
    field(d,'Cognitive load','High · 80%',28,499,188); field(d,'Protection','Committed  ▾',234,499,178);
    field(d,'Prerequisite · finish to start','Portfolio direction  ×',28,583,384);
    hline(d,0,752,440); btn(d,'Cancel',188,777,94); btn(d,'Save task',296,777,116,'primary');
  }
}
taskScreen(); taskScreen(true);

sheet('06-routines-study'); screen('06-routines-study');
chrome('Routines & study'); heading('Routines & study','Repeat what matters. Space what you want to remember.');
const routine=card(root,'Recurring activities manager',252,195,532,588);
label(routine,'01   RECURRING ACTIVITIES',20,23); btn(routine,'New routine',394,13,118);
[
  ['Morning review','Weekdays · 08:00–09:00','20 min',3],
  ['Reading group','Every Sunday · 10:00–12:00','60 min',0],
  ['Evening walk','Daily · 18:00–20:00','25 min',3],
  ['Weekly reset','Every 7 days · 16:00–19:00','30 min',4],
].forEach(([title,sub,dur,cat],i)=>{
  const y=77+i*72; hline(routine,20,y,492);
  rect(routine,title+' marker',20,y+19,3,32,categories[cat][1],null,2);
  tx(routine,title,33,y+14,'sub'); detail(routine,sub,33,y+41); tx(routine,dur,426,y+28,'micro','muted');
});
hline(routine,20,365,492); label(routine,'EDIT ROUTINE',20,391);
field(routine,'Repeat','Weekdays  ▾',20,420,210); field(routine,'Window','08:00–09:00',247,420,265);
btn(routine,'Save routine',20,508,136,'primary'); btn(routine,'Remove',172,508,90);
const study=card(root,'Spaced repetition builder',808,195,604,588);
label(study,'02   STUDY PLAN BUILDER',20,23); tx(study,'Statistics practice',20,58,'section');
field(study,'Project','Reading group  ▾',20,106,272); field(study,'Target date','Sun 11 Oct · 18:00',310,106,274);
field(study,'Sessions','3',20,183,125); field(study,'Minutes per session','30',165,183,200); field(study,'Minimum gap','24 h',385,183,199);
field(study,'Ideal spacing','48 h · 72 h',20,261,272); field(study,'Maximum gap','72 h',310,261,274);
hline(study,20,345,564); label(study,'PROPOSED SESSION SPACING',20,367);
[
  ['01','Tue 06','Recall fundamentals'],['02','Thu 08','Practice retrieval'],['03','Sun 11','Consolidate'],
].forEach(([i,date,title],j)=>{
  const x=20+j*189; rect(study,'Session '+i,x,397,176,68,'select',null,4);
  tx(study,i+'  /  '+date,x+10,406,'micro','primary'); tx(study,title,x+10,435,'detail');
});
btn(study,'Create study plan',414,508,170,'primary');
footer(root,'Generated sessions appear in Calendar and can be logged from the block inspector.');

sheet('07-settings-states');
function settingsScreen(name,index) {
  screen(name,index); chrome('Settings','Workspace / Settings'); heading('Settings','Customize how your workspace plans the week.');
  const prefs=card(root,'Planning preferences',252,193,644,569);
  label(prefs,'PLANNING PREFERENCES',20,19);
  const rows=[
    ['Chronotype','Balanced · peak 10:30'],['Holistic 24-hour planning','Include sleep, meals and recovery.'],
    ['Sustainable focus cap','Limit consecutive work to 120 minutes.'],['Sleep target','8 h 00 m'],
    ['Ideal deep work session','75 min'],
  ];
  rows.forEach(([title,sub],i)=>{
    const y=60+i*84; hline(prefs,20,y,604); tx(prefs,title,20,y+14,'sub'); detail(prefs,sub,20,y+44);
    if(i===1||i===2) toggle(prefs,577,y+23,true);
    else btn(prefs,'Change',522,y+18,102);
  });
  hline(prefs,20,481,604); detail(prefs,'Updates apply the next time you schedule.',20,509);
  const blocks=card(root,'Blocked windows',920,193,492,356);
  label(blocks,'BLOCKED WINDOWS',20,19); btn(blocks,'Add window',350,10,122);
  [['Design group check-in','Mon 5 Oct · 11:30–12:00'],['Personal appointment','Wed 7 Oct · 15:00–15:45'],['Weekly review','Fri 9 Oct · 09:00–10:00']].forEach(([title,sub],i)=>{
    const y=66+i*76; hline(blocks,20,y,452); tx(blocks,title,20,y+11,'strong'); detail(blocks,sub,20,y+38); btn(blocks,'Remove',380,y+14,92);
  });
  const data=card(root,'Local data',920,570,492,192);
  label(data,'WORKSPACE DATA',20,20); detail(data,'Your workspace is stored on this device.',20,54);
  btn(data,'Load sample week',20,94,168); btn(data,'Reset workspace',202,94,165);
  detail(data,'Reset requires confirmation.',20,149);
  footer(root,'Local workspace  /  Preferences apply to this device.');
}
settingsScreen('07-settings-states',0);
settingsScreen('07b-command-palette',1);
const scrim=rect(root,'Modal backdrop',0,0,1440,900,'ink');
scrim.opacity=.22;
const commands=card(root,'Command palette dialog',411,166,618,502);
tx(commands,'Quick actions',24,20,'section'); btn(commands,'Esc',538,15,56);
field(commands,'SEARCH COMMANDS','Type a command or search tasks…',24,71,570);
label(commands,'SUGGESTED',24,158);
[
  ['Auto-schedule','Build a new weekly plan','↵'],['Review a disruption','Preview changes before applying','R'],
  ['Create task','Add to your workspace','N'],['Go to today','Open Today & focus','T'],
  ['Open calendar','Go to your current week','C'],
].forEach(([name,desc,key],i)=>{
  const y=181+i*52;
  if(!i) rect(commands,'Keyboard selection',12,y,594,50,'select','primary',4);
  else hline(commands,24,y,570);
  tx(commands,name,24,y+8,'strong'); detail(commands,desc,24,y+28);
  tx(commands,key,566,y+17,'micro','muted');
});
hline(commands,24,454,570); detail(commands,'↑ ↓ Navigate    ↵ Run     Esc Close',24,472);

screen('07c-overload-triage',2); chrome('Today','Today / Review disruption');
heading('Review schedule changes','New fixed meeting on Monday, 5 October · 14:00–14:45');
const warn=callout(root,'45 minutes need a new home','The meeting displaces one block and pushes a flexible task out. Nothing has been applied.',252,190,1160,'riskBg');
badge(warn,'Conflict',1059,15,'risk',82);
const comparison=card(root,'Proposed moves',252,294,802,484);
label(comparison,'PROPOSED CHANGES',20,24); label(comparison,'BEFORE',393,77); label(comparison,'AFTER',579,77);
[
  ['Build homepage','Portfolio refresh','Mon 14:00','Mon 14:45','Move'],
  ['Review type scale','Portfolio refresh','Mon 15:30','Tue 09:30','Defer'],
  ['Lunch','Essential · protected','Mon 12:30','Mon 12:30','Keep'],
  ['Design group check-in','Fixed · protected','Mon 11:30','Mon 11:30','Keep'],
].forEach(([name,sub,from,to,action],i)=>{
  const y=105+i*78; hline(comparison,20,y,762); tx(comparison,name,20,y+16,'strong'); detail(comparison,sub,20,y+42);
  tx(comparison,from,393,y+28,'micro','muted'); tx(comparison,to,579,y+28,'micro',action==='Defer'?'risk':'primary');
  badge(comparison,action,704,y+23,action==='Defer'?'risk':action==='Keep'?'fixed':'primary',64);
});
detail(comparison,'Hard deadlines, meetings and essential routines stay protected.',20,437);
const decision=card(root,'Replan decision',1078,294,334,484);
label(decision,'WHAT CHANGED',20,24); tx(decision,'1 move',20,58,'section'); tx(decision,'1 deferral',20,104,'section');
hline(decision,20,155,294); tx(decision,'Protected',20,177,'sub');
detail(decision,'Fixed meetings, sleep and recovery',20,212);
tx(decision,'At risk',20,263,'sub','risk'); detail(decision,'Review type scale loses Monday slack.',20,298);
btn(decision,'Apply changes',20,357,294,'primary'); btn(decision,'Keep original plan',20,407,294);
footer(root,'If no feasible plan exists, show the blocking constraints and ask which flexible work may move.');

screen('07d-replan-blocked',3); chrome('Today','Today / Review disruption');
heading('No feasible plan yet','New fixed meeting on Monday, 5 October · 14:00–14:45');
callout(root,'Two fixed meetings overlap','Ordo cannot move either commitment. Your existing schedule is unchanged.',252,190,1160,'riskBg');
const conflict=card(root,'Blocking constraints',252,294,802,302);
label(conflict,'BLOCKING CONSTRAINTS',20,22);
[
  ['Client review','Monday · 13:30–14:30','Existing'],
  ['Stakeholder meeting','Monday · 14:00–14:45','New'],
].forEach(([name,time,status],i)=>{
  const y=62+i*73; hline(conflict,20,y,762); tx(conflict,name,20,y+14,'strong'); detail(conflict,time,20,y+40);
  badge(conflict,status,688,y+20,i?'risk':'fixed',74);
});
detail(conflict,'Overlapping interval: 14:00–14:30. Adjust the new time and preview again.',20,236);
const fix=card(root,'Resolve conflict',1078,294,334,302);
label(fix,'NEXT STEP',20,23); tx(fix,'Change the new meeting',20,57,'sub');
detail(fix,'The current plan stays in place.',20,94);
btn(fix,'Edit meeting time',20,148,294,'primary'); btn(fix,'Cancel replan',20,198,294);
footer(root,'No changes applied  /  Existing tasks, commitments and recovery remain scheduled.');

await figma.setCurrentPageAsync(page);
first.remove();
return 'Created seven native OpenPencil pages';
