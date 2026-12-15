// SPDX-License-Identifier: AGPL-3.0-only
const color = {
  white:'#FFFFFF', inset:'#F6F5F4', rule:'#EAEAE8', border:'#E2E2DF', ink:'#111111',
  secondary:'#6B6B6B', muted:'#9B9B9B', action:'#18181B', red:'#DC2626',
  task:'#EBF3FE', taskInk:'#1D4ED8', sleep:'#EEF2F6', sleepInk:'#334155',
  meal:'#FDF3E3', mealInk:'#9A5B13', recovery:'#ECF6EE', recoveryInk:'#2E6F40',
  free:'#FAF0EC', freeInk:'#9A4A35', fixed:'#F3F3F1', fixedInk:'#404040',
};
const font = style => ({family:'Inter',style});
for (const weight of ['Regular','Medium','SemiBold']) await figma.loadFontAsync(font(weight));
const scale = { title:[22,'SemiBold',28], section:[14,'SemiBold',19], body:[13,'Regular',17], row:[13,'Medium',17], meta:[12,'Regular',15] };
const styles = {};
for (const [name,[size,weight,leading]] of Object.entries(scale)) {
  const s=figma.createTextStyle();
  s.name='Ordo / '+name; s.fontName=font(weight); s.fontSize=size;
  s.lineHeight={unit:'PIXELS',value:leading};
  if(name==='title') s.letterSpacing={unit:'PIXELS',value:-.55};
  styles[name]=s;
}
const rgb = hex => ({r:parseInt(hex.slice(1,3),16)/255,g:parseInt(hex.slice(3,5),16)/255,b:parseInt(hex.slice(5,7),16)/255});
const palette=figma.variables.createVariableCollection('Ordo light');
const tokens={};
for(const [name,hex] of Object.entries(color)){
  const v=figma.variables.createVariable(name,palette,'COLOR'); v.setValueForMode(palette.defaultModeId,rgb(hex)); tokens[name]=v;
}
const paint=(key,opacity=1)=>figma.variables.setBoundVariableForPaint({type:'SOLID',color:rgb(color[key]),opacity},'color',tokens[key]);
let page, root;
const controls=new Map();
const initial=figma.currentPage;
function attach(p,n,name,x,y,w,h){
  p.appendChild(n); n.name=name; n.resize(w,h); n.x=x; n.y=y; return n;
}
function box(p,name,x,y,w,h,fill=null,stroke=null,radius=0){
  const n=attach(p,figma.createRectangle(),name,x,y,w,h);
  n.fills=fill?[paint(fill)]:[]; n.strokes=stroke?[paint(stroke)]:[]; n.strokeAlign='INSIDE'; n.cornerRadius=radius; return n;
}
function frame(p,name,x,y,w,h,fill=null){
  const n=attach(p,figma.createFrame(),name,x,y,w,h); n.fills=fill?[paint(fill)]:[]; n.clipsContent=false; return n;
}
function text(p,s,x,y,kind='body',ink='ink',align='left'){
  const n=figma.createText(); p.appendChild(n); n.name=s;
  const [size,weight]=scale[kind]; n.fontName=font(weight); n.fontSize=size;
  n.characters=s; n.textStyleId=styles[kind].id; n.textAutoResize='WIDTH_AND_HEIGHT'; n.fills=[paint(ink)];
  n.x=x-(align==='right'?n.width:align==='center'?n.width/2:0); n.y=y; return n;
}
const meta=(p,s,x,y,align='left')=>text(p,s,x,y,'meta','secondary',align);
const line=(p,x,y,w,ink='rule')=>box(p,'Divider',x,y,w,1,ink);
const vert=(p,x,y,h,ink='rule')=>box(p,'Vertical divider',x,y,1,h,ink);
function segment(p,x1,y1,x2,y2,ink='secondary'){
  const n=box(p,'Vector stroke',0,0,Math.hypot(x2-x1,y2-y1),1.2,ink);
  n.rotation=-Math.atan2(y2-y1,x2-x1)*180/Math.PI; n.x=x1; n.y=y1;
}
function check(p,x,y,done=false,radio=false){
  box(p,radio?'Choice outline':'Completion outline',x,y,14,14,done&&!radio?'action':'white','secondary',radio?7:3);
  if(!done)return;
  if(radio)box(p,'Selected center',x+4,y+4,6,6,'action',null,3);
  else {segment(p,x+3,y+7,x+6,y+10,'white'); segment(p,x+6,y+10,x+11,y+4,'white');}
}
function button(p,s,x,y,w,mode='outline',master=false){
  const key=[s,w,mode].join('|');
  const name='Action: '+s;
  if(!master&&controls.has(key))return attach(p,controls.get(key).createInstance(),name,x,y,w,30);
  const n=master?attach(p,figma.createComponent(),name,x,y,w,30):frame(p,name,x,y,w,30);
  if(master){ n.fills=[]; controls.set(key,n); }
  box(n,'Button surface',0,0,w,30,mode==='primary'?'action':mode==='outline'?'white':'inset',mode==='primary'?null:'border',6);
  text(n,s,w/2,6,'row',mode==='primary'?'white':mode==='disabled'?'secondary':'ink','center');
  return n;
}
function field(p,label,value,x,y,w,dropdown=false){
  meta(p,label,x,y); box(p,label+' field',x,y+20,w,30,'white','border',6);
  text(p,value,x+10,y+26);
  if(dropdown){segment(p,x+w-20,y+32,x+w-16,y+36); segment(p,x+w-16,y+36,x+w-12,y+32);}
}
function switchAt(p,x,y,on=true){
  box(p,'Switch track',x,y-2,34,24,on?'action':'inset','border',12);
  box(p,'Thumb',x+(on?16:2),y+1,18,18,'white',on?null:'border',9);
}
function icon(p,name,x,y){
  const s=(a,b,c,d)=>segment(p,x+a,y+b,x+c,y+d);
  if(name==='Today'){
    box(p,'Clock face',x,y,14,14,null,'secondary',7); s(7,3,7,7); s(7,7,10,8);
  } else if(name==='Calendar'){
    box(p,'Calendar outline',x,y+1,14,12,null,'secondary',2); s(1,5,13,5); s(4,0,4,4); s(10,0,10,4);
  } else if(name==='Tasks'){
    box(p,'Task outline',x+1,y+1,12,12,null,'secondary',3); s(4,7,6,9); s(6,9,10,5);
  } else if(name==='Routines'){
    s(2,5,2,3); s(2,3,12,3); s(12,3,9,0); s(12,3,9,6); s(12,9,12,11); s(12,11,2,11); s(2,11,5,8); s(2,11,5,14);
  } else {
    for(const [dy,dx] of [[3,4],[7,9],[11,6]]){s(0,dy,14,dy); box(p,'Slider',x+dx-1,y+dy-2,3,5,'inset','secondary',1);}
  }
}
function sheet(name){page=figma.createPage(); page.name=name;}
function screen(name,index=0){root=frame(page,name,index*1504,0,1440,900,'white'); root.clipsContent=true;}
function chrome(active,disabled=false){
  box(root,'Navigation rail',0,0,220,900,'inset'); vert(root,219,0,900);
  text(root,'Ordo',20,22,'section');
  ['Today','Calendar','Tasks','Routines','Settings'].forEach((s,i)=>{
    const y=66+i*34;
    if(s===active) box(root,'Current destination',10,y,200,30,'white','rule',6);
    icon(root,s,21,y+8); text(root,s,45,y+6,s===active?'row':'body');
  });
  line(root,20,812,180); meta(root,'Local workspace',20,830);
  button(root,'Quick actions',20,851,180);
  line(root,220,55,1220); meta(root,active,244,20);
  button(root,'Auto-schedule',1280,12,136,disabled?'disabled':'primary');
}
function heading(s,context){
  text(root,s,244,78,'title');
  if(context) meta(root,context,244,112);
}
function drawer(s,context){
  const d=frame(root,s+' panel',1000,56,440,844,'white');
  vert(d,0,0,844); text(d,s,24,22,'title'); meta(d,context,24,58);
  button(d,'Close',352,21,64); line(d,0,86,440); return d;
}
const categories=[
  ['Task','task','taskInk'],['Sleep','sleep','sleepInk'],['Meal','meal','mealInk'],
  ['Recovery','recovery','recoveryInk'],['Discretionary','free','freeInk'],['Fixed meeting','fixed','fixedInk'],
];
function dot(p,x,y,ink='secondary'){box(p,'Status dot',x,y,6,6,ink,null,3);}
function range(p,x,y,w,low,estimate,high,max=120){
  box(p,'Estimate scale',x,y,w,2,'rule');
  box(p,'Optimistic to pessimistic interval',x+w*low/max,y,w*(high-low)/max,2,'muted');
  box(p,'Expected duration',x+w*estimate/max-1,y-2,2,6,'action');
}
function block(p,s,x,y,w,h,cat,flexible=false,selected=false){
  const [name,fill,ink]=categories[cat];
  const n=box(p,s+' block',x,y,w,h,fill,null,6);
  const tone=(a,b)=>Object.fromEntries(Object.keys(a).map(k=>[k,(a[k]+2*b[k])/3]));
  n.strokes=[selected?paint(ink):{type:'SOLID',color:tone(rgb(color[ink]),rgb(color[fill])),opacity:1}];
  if(flexible)n.dashPattern=[3,2];
  const t=text(p,s,x+7,y+(h<22?.5:4),'meta',ink);
  if(t.width>w-14||t.y+t.height>y+h)throw new Error(name+' block title does not fit: '+s);
}
function pair(p,name,value,x,right,y){
  meta(p,name,x,y); text(p,value,right,y,'body','ink','right');
}
sheet('01-design-system'); screen('01-design-system'); chrome('Settings');
heading('Design system','Ordo desktop');
text(root,'Typography',244,166,'section');
[['Page title','title','22 px / Semibold'],['Section title','section','14 px / Semibold'],['Task title','row','13 px / Medium'],['06:00 · 10:42 · 120 min','meta','12 px / Regular']].forEach(([s,k,size],i)=>{
  const y=199+i*49; line(root,244,y,530); text(root,s,244,y+10,k); meta(root,size,774,y+14,'right');
});
text(root,'Controls',826,166,'section'); line(root,826,199,590);
button(root,'Auto-schedule',826,214,136,'primary',true); button(root,'Add task',974,214,94); button(root,'Auto-schedule',1080,214,136,'disabled',true);
switchAt(root,1240,219); check(root,1300,222,true,true);
line(root,826,262,590); field(root,'Project','Portfolio refresh',826,277,220,true); field(root,'Window','10:30–11:15',1062,277,220);
text(root,'Surfaces',244,442,'section');
[['Canvas','white'],['Sidebar','inset'],['Divider','rule'],['Text','ink'],['Secondary','secondary'],['Muted','muted']].forEach(([s,key],i)=>{
  const x=244+i*96; box(root,s,x,474,83,44,key,'rule',6); meta(root,s,x,528); meta(root,color[key],x,550);
});
text(root,'Calendar categories',826,442,'section');
categories.forEach(([name],i)=>block(root,name,826+(i%3)*194,474+Math.floor(i/3)*48,180,34,i,i===4));
line(root,244,616,1172);
text(root,'Schedule states',244,639,'section');
block(root,'Committed session',244,675,169,34,0);
block(root,'Flexible session',425,675,169,34,0,true);
text(root,'Deadline missed',826,684,'body','red');
text(root,'Your day is open',244,758,'section'); button(root,'Create first task',244,784,144,'primary');
text(root,'Two meetings overlap',826,758,'section'); meta(root,'14:00–14:30',826,784);

sheet('02-onboarding');
function onboarding(step){
  screen(step?'02b-onboarding-guardrails':'02-onboarding',step);
  box(root,'Setup rail',0,0,220,900,'inset'); vert(root,219,0,900); text(root,'Ordo',20,22,'section');
  ['Chronotype','Guardrails'].forEach((s,i)=>{
    if(i===step)box(root,'Current step',10,66+i*34,200,30,'white','rule',6);
    check(root,21,74+i*34,i<step,true); text(root,s,45,72+i*34,i===step?'row':'body');
  });
  meta(root,'Local workspace',20,830);
  const x=292,w=644;
  text(root,step?'Set your planning guardrails':'When are you most alert?',x,100,'title');
  meta(root,step?'Balanced chronotype · estimated peak at 10:30':'Choose the rhythm that best matches your day.',x,137);
  if(!step){
    [['Early Bird','09:00','22:00'],['Balanced','10:30','23:00'],['Night Owl','14:30','00:30']].forEach(([s,peak,rest],i)=>{
      const y=188+i*66; line(root,x,y,w); check(root,x+6,y+17,i===1,true);
      text(root,s,x+32,y+14,'section'); meta(root,'Peak '+peak,x+300,y+17); meta(root,'Wind down '+rest,x+w,y+17,'right');
    });
    line(root,x,386,w); button(root,'Continue',x+w-100,411,100,'primary');
  }else{
    line(root,x,188,w);
    field(root,'Sleep target','8 h',x,212,196); field(root,'Continuous focus limit','120 min',x+225,212,196);
    line(root,x,291,w); text(root,'Include sleep, meals and recovery',x,313,'row'); switchAt(root,x+w-34,311);
    line(root,x,361,w);
    button(root,'Back',x,388,66); button(root,'Load sample week',x+78,388,146);
    button(root,'Start with empty workspace',x+w-222,388,222,'primary');
  }
}
onboarding(0); onboarding(1);

sheet('03-today-focus');
function today(empty=false){
  screen(empty?'03b-today-empty':'03-today-focus',+empty); chrome('Today',empty);
  heading('Monday, 5 October','Today');
  const x=244,end=1096;
  vert(root,1120,56,844);
  text(root,'Readiness',1144,84,'section');
  if(empty){
    meta(root,'No plan yet',1144,111);
    text(root,'Your day is open',x,195,'section'); button(root,'Create first task',x,228,144,'primary'); return;
  }
  const sessions=[
    ['08:30','Morning review','20 min','Committed','Done',.38],
    ['09:00','Portfolio direction','75 min','Committed','Done',.58],
    ['10:30','Draft interaction notes','45 min','Committed','In progress',.74],
    ['11:30','Design group check-in','30 min','Fixed','Upcoming',.70],
    ['12:30','Lunch','30 min','Essential','Protected',.56],
    ['13:15','Walk and reset','15 min','Essential','Protected',.49],
    ['13:30','Collect references','20 min','Flexible','Suggested',.48],
    ['14:00','Build homepage','90 min','Committed','Upcoming',.53],
  ];
  box(root,'Current session band',x,151,end-x,82,'inset');
  meta(root,'Focus session',x+14,163); text(root,'Draft interaction notes',x+14,184,'section');
  meta(root,'Elapsed 24:08 / 45:00 · ends 11:15',end-14,163,'right');
  button(root,'Pause',end-232,188,64); button(root,'+15m',end-160,188,64); button(root,'Done',end-88,188,74,'primary');
  text(root,'Next up',x,263,'section'); text(root,'Collect references',x+88,263,'row');
  meta(root,'13:30–13:50 · between Walk and Build homepage',x+88,285);
  button(root,'Use this gap',end-110,263,110);
  line(root,x,321,end-x);
  text(root,'Timeline',x,345,'section'); meta(root,'Alertness',x+94,347);
  meta(root,'Protection',end-230,347,'right'); meta(root,'Status',end-12,347,'right');
  sessions.forEach(([time,title,duration,tier,status,alert],i)=>{
    const y=376+i*48; line(root,x,y,end-x);
    meta(root,time,x,y+16); box(root,'Alertness sample',x+76,y+1,3,47,'fixedInk',null,0).opacity=alert;
    if(tier==='Flexible')box(root,'Flexible session outline',x+93,y+6,453,36,'white','border',6).dashPattern=[3,2];
    if(status==='In progress')box(root,'Current session selection',x+93,y+6,453,36,'inset',null,6);
    text(root,title,x+104,y+15,'row'); meta(root,duration,x+533,y+16,'right');
    meta(root,tier,end-230,y+16,'right'); text(root,status,end-12,y+15,status==='In progress'?'row':'body','secondary','right');
  });
  line(root,x,760,end-x);
  [['Sleep debt','35 min'],['Circadian alertness','74%'],['Duration bias','1.08×']].forEach(([k,v],i)=>{
    const y=121+i*44; line(root,1144,y,272); pair(root,k,v,1144,1416,y+13);
  });
  line(root,1144,253,272); text(root,'Quick replan',1144,282,'section');
  field(root,'Disruption','Fixed meeting',1144,314,272,true); field(root,'Window','Today · 14:00–14:45',1144,379,272);
  button(root,'Review changes',1144,447,272);
}
today(); today(true);

sheet('04-calendar-7day');
const days=['Mon 5','Tue 6','Wed 7','Thu 8','Fri 9','Sat 10','Sun 11'];
const week=[
  [[9,1.25,'Direction',0],[10.5,.75,'Draft notes',0],[11.5,.5,'Design group',5],[12.5,.5,'Lunch',2],[13.25,.25,'Walk',3],[14,1.5,'Homepage',0],[15.5,.75,'Type scale',0,true],[19,1.25,'Free time',4,true]],
  [[9,1.5,'Homepage',0],[12,.75,'Lunch',2],[14,1.5,'Statistics',0,true],[18,1,'Free time',4,true]],
  [[8.5,1.5,'Writing',0,true],[11,1,'1:1',5],[12.5,.75,'Lunch',2],[16,1,'Recovery',3]],
  [[9.5,1.5,'Homepage',0],[12,.75,'Lunch',2],[14,1.5,'Statistics',0,true],[18.5,1.25,'Free time',4,true]],
  [[9,1.5,'Design review',5],[12.5,.75,'Lunch',2],[14,1.5,'Ship folio',0],[17,1,'Recovery',3]],
  [[9,1.5,'Reading group',5],[12,.75,'Lunch',2],[16,1.5,'Outdoors',4,true]],
  [[9.5,1.5,'Statistics',0,true],[12,.75,'Lunch',2],[17,1.5,'Free time',4,true]],
];
function calendar(inspect=false){
  screen(inspect?'04b-calendar-inspector':'04-calendar-7day',+inspect); chrome('Calendar');
  const left=244, start=330,end=inspect?976:1416,col=(end-start)/7, top=206, body=250;
  const yAt=h=>body+(h-6)*28+Math.max(0,Math.min(h-11,3))*44, bottom=yAt(23.5);
  heading('5–11 October','Local time · 06:00–23:30 · 11:00–14:00 expanded');
  button(root,'Today',244,151,64);
  [false,true].forEach((next,i)=>{
    const x=316+i*35;
    box(root,next?'Next week':'Previous week',x,151,30,30,'white','border',6);
    const sign=next?1:-1;
    segment(root,x+15-sign*2,159,x+15+sign*3,166); segment(root,x+15+sign*3,166,x+15-sign*2,173);
  });
  let keyX=395;
  categories.forEach(([s,fill,ink])=>{
    box(root,s+' legend swatch',keyX,162,8,8,fill,ink,2);
    keyX+=meta(root,s,keyX+13,158).width+23;
  });
  button(root,'24 h',end-128,151,52); button(root,'Waking',end-70,151,70,'selected');
  box(root,'Calendar grid',left,top,end-left,bottom-top,'white','rule');
  box(root,'Sleep band',left+1,top+23,end-left-2,21,'sleep');
  meta(root,'Sleep',left+8,top+26);
  days.forEach((day,i)=>{
    const x=start+i*col;
    if(!i)box(root,'Today column header',x,top+1,col,22,'inset');
    text(root,day,x+8,top+4,'meta');
    text(root,'23:30–06:00',x+8,top+26,'meta','sleepInk'); vert(root,x,top,bottom-top);
  });
  const energy=[.17,.24,.38,.58,.74,.70,.56,.49,.53,.49,.44,.42,.36,.29,.23,.19,.15,.12];
  for(let hour=6;hour<24;hour++){
    const y=yAt(hour);
    line(root,left,y,end-left);
    meta(root,String(hour).padStart(2,'0')+':00',left+8,y+3);
    box(root,'Circadian alertness',start-5,y,3,yAt(Math.min(hour+1,23.5))-y,'sleepInk').opacity=energy[hour-6];
  }
  meta(root,'23:30',left+8,bottom+2); line(root,left,bottom,end-left);
  const now=yAt(10.7);
  box(root,'Current time',left+42,now-8,37,17,'red',null,4); text(root,'10:42',left+60.5,now-7,'meta','white','center');
  line(root,left+79,now,start+3-(left+79),'red');
  line(root,start+col-3,now,3,'red');
  for(const [i,day] of week.entries())for(const [h,d,s,cat,flex] of day){
    const narrow={'Reading group':'Reading','Design review':'Review','Design group':'Check-in'};
    const title=inspect?(narrow[s]??s):s;
    block(root,title,start+i*col+3,yAt(h),col-6,yAt(h+d)-yAt(h),cat,flex,inspect&&i===0&&h===10.5);
  }
  if(inspect){
    const d=drawer('Block inspector','Monday, 5 October');
    text(d,'Draft interaction notes',24,109,'section'); meta(d,'10:30–11:15 · Portfolio refresh',24,135);
    meta(d,'Committed',416,111,'right'); line(d,24,170,392);
    text(d,'Why here',24,191,'section');
    [['Circadian alertness','74% · near 10:30 peak'],['Deadline','Today 17:00'],['Dependency met','Direction'],['Remaining slack','25 min']].forEach(([k,v],i)=>pair(d,k,v,24,416,225+i*33));
    line(d,24,352,392); text(d,'PERT estimate',24,374,'section'); meta(d,'30 / 45 / 75 min',416,376,'right');
    range(d,24,415,392,30,47.5,75,90);
    line(d,24,445,392); text(d,'Log execution',24,469,'section');
    field(d,'Effective effort','45 min',24,503,188); field(d,'Extra time','15 min',228,503,188);
    box(d,'Schedule impact band',24,579,392,65,'inset');
    text(d,'Schedule impact',36,591,'row'); meta(d,'+15 min moves Review type scale to 15:45',36,616);
    button(d,'Log progress',24,672,120,'primary'); button(d,'Mark complete',156,672,124);
  }
}
calendar(); calendar(true);

sheet('05-tasks-projects');
const tasks=[
  ['Draft interaction notes','Portfolio refresh',[30,45,75],'Today 17:00','High','Committed','Direction','25 min'],
  ['Review type scale','Portfolio refresh',[15,20,35],'Today 18:00','Medium','Flexible','—','2 h'],
  ['Build homepage','Portfolio refresh',[60,90,120],'Fri 17:00','High','Committed','Draft notes','1 d'],
  ['Prepare discussion notes','Reading group',[30,45,60],'Thu 19:00','Medium','Flexible','—','2 d'],
  ['Collect references','Portfolio refresh',[15,30,45],'Fri 16:00','Low','Flexible','—','3 d'],
  ['Send reading prompts','Reading group',[10,15,20],'Fri 18:00','Low','Committed','Discussion','4 d'],
  ['Outline revised homepage','Portfolio refresh',[30,45,75],'Done','Medium','Flexible','—','—'],
  ['Portfolio direction','Portfolio refresh',[45,60,75],'Done','High','Committed','—','—'],
];
function tasksPage(edit=false){
  screen(edit?'05b-task-editor':'05-tasks-projects',+edit); chrome('Tasks');
  heading('Tasks','6 open · 2 completed');
  const x=449,end=edit?976:1416,w=end-x;
  const navTop=156;
  text(root,'Projects',244,navTop,'section'); button(root,'+',382,navTop-5,29);
  ['All tasks','Portfolio refresh','Reading group','No project'].forEach((s,i)=>{
    const y=195+i*34;
    if(!i)box(root,'Selected project',239,y,175,30,'inset',null,6);
    text(root,s,248,y+6,i?'body':'row'); meta(root,['8','5','3','0'][i],402,y+8,'right');
  });
  vert(root,426,151,627);
  button(root,'All',x,151,44,'selected'); button(root,'Open',x+51,151,57); button(root,'Completed',x+115,151,104);
  button(root,'Filter',end-155,151,59); button(root,'New task',end-88,151,88,'primary');
  const cols=edit?[37,312,360]:[37,362,405,539,637,756,950];
  const heads=edit?['Task','PERT','Deadline']:['Task','PERT','Deadline','Load','Protection','Depends on','Slack'];
  line(root,x,200,w);
  heads.forEach((s,i)=>meta(root,s,x+cols[i],215,i===1||i===6?'right':'left'));
  tasks.forEach(([title,project,[lo,mid,hi],due,load,tier,dep,slack],i)=>{
    const y=245+i*55;
    if(edit&&!i)box(root,'Selected task',x,y,w,55,'inset');
    line(root,x,y,w); check(root,x+8,y+20,i>=6);
    text(root,title,x+cols[0],y+9,'row');
    meta(root,project,x+cols[0],y+29);
    const exp=(lo+4*mid+hi)/6;
    text(root,Number(exp.toFixed(1))+' min',x+cols[1],y+10,'row','ink','right'); range(root,x+cols[1]-66,y+36,66,lo,exp,hi);
    meta(root,due,x+cols[2],y+20);
    if(!edit){
      meta(root,load,x+cols[3],y+20);
      if(tier==='Committed')dot(root,x+cols[4],y+25,'fixedInk');
      else box(root,'Flexible status outline',x+cols[4],y+25,6,6,null,'secondary',3);
      meta(root,tier,x+cols[4]+13,y+20);
      meta(root,dep,x+cols[5],y+20); meta(root,slack,x+cols[6],y+20,'right');
    }
  });
  line(root,x,685,w);
  if(edit){
    const d=drawer('Edit task','Portfolio refresh');
    field(d,'Task name','Draft interaction notes',24,108,392);
    field(d,'Project','Portfolio refresh',24,174,392,true);
    line(d,24,244,392); text(d,'PERT estimate',24,261,'section');
    field(d,'Optimistic','30 min',24,290,120); field(d,'Most likely','45 min',160,290,120); field(d,'Pessimistic','75 min',296,290,120);
    field(d,'Deadline','Mon 5 Oct · 17:00',24,359,188); field(d,'Deadline kind','Soft',228,359,188,true);
    field(d,'Cognitive load','High',24,425,188,true); field(d,'Protection','Committed',228,425,188,true);
    field(d,'Dependency','Portfolio direction',24,491,392,true);
    line(d,0,771,440); button(d,'Cancel',225,790,78); button(d,'Save task',315,790,101,'primary');
  }
}
tasksPage(); tasksPage(true);

sheet('06-routines-study'); screen('06-routines-study'); chrome('Routines');
heading('Routines & study');
const left=244, split=800, right=824, end=1416;
text(root,'Recurring activities',left,158,'section'); button(root,'New routine',split-138,150,114);
text(root,'Study plan',right,158,'section');
vert(root,split,151,578);
[
  ['Morning review','Weekdays','08:00–09:00','20 min'],
  ['Reading group','Sunday','10:00–12:00','60 min'],
  ['Evening walk','Daily','18:00–20:00','25 min'],
  ['Weekly reset','Every 7 days','16:00–19:00','30 min'],
].forEach(([title,repeat,hours,duration],i)=>{
  const y=197+i*51;
  if(!i)box(root,'Selected routine',left,y,split-left-24,51,'inset');
  line(root,left,y,split-left-24);
  text(root,title,left+10,y+8,'row'); meta(root,repeat+' · '+hours,left+10,y+28); meta(root,duration,split-34,y+19,'right');
});
line(root,left,401,split-left-24); text(root,'Edit Morning review',left,426,'section');
field(root,'Repeat','Weekdays',left,463,235,true); field(root,'Window','08:00–09:00',left+251,463,281);
button(root,'Save routine',left,535,113,'primary'); button(root,'Remove',left+125,535,82);
line(root,right,197,end-right);
field(root,'Name','Statistics practice',right,220,286); field(root,'Project','Reading group',right+306,220,286,true);
field(root,'Target date','Sun 11 Oct · 18:00',right,288,286); field(root,'Minutes per session','30 min',right+306,288,286);
field(root,'Sessions','3',right,356,120); field(root,'Minimum gap','24 h',right+136,356,144);
field(root,'Ideal spacing','48 h · 72 h',right+296,356,144); field(root,'Maximum gap','72 h',right+456,356,136);
text(root,'Proposed sessions',right,445,'section');
[['Tue 6','Recall fundamentals'],['Thu 8','Practice retrieval'],['Sun 11','Consolidate']].forEach(([day,title],i)=>{
  const y=480+i*44; line(root,right,y,end-right); meta(root,day,right,y+13); text(root,title,right+104,y+12,'row');
});
line(root,right,612,end-right); button(root,'Create study plan',right,638,151,'primary');

sheet('07-settings-states');
function settings(overlay=false){
  screen(overlay?'07b-command-palette':'07-settings-states',+overlay); chrome('Settings');
  heading('Settings');
  text(root,'Planning',244,153,'section'); text(root,'Blocked windows',955,153,'section');
  button(root,'Add window',1310,145,106);
  vert(root,927,145,578);
  [
    ['Chronotype','Balanced · peak at 10:30',false],
    ['Holistic scheduling','Include sleep, meals and recovery',true],
    ['Continuous focus limit','120 minutes',true],
    ['Sleep target','8 hours',false],
    ['Ideal focus session','75 minutes',false],
  ].forEach(([s,sub,isSwitch],i)=>{
    const y=191+i*64; line(root,244,y,659); text(root,s,244,y+12,'row'); meta(root,sub,244,y+34);
    if(isSwitch)switchAt(root,867,y+22); else button(root,'Change',825,y+17,78);
  });
  line(root,244,511,659);
  [
    ['Design group check-in','Mon 5 Oct · 11:30–12:00'],
    ['Personal appointment','Wed 7 Oct · 15:00–15:45'],
    ['Weekly review','Fri 9 Oct · 09:00–10:00'],
  ].forEach(([s,sub],i)=>{
    const y=191+i*64; line(root,955,y,461); text(root,s,955,y+12,'row'); meta(root,sub,955,y+34);
    button(root,'Remove',1340,y+17,76);
  });
  line(root,955,383,461); text(root,'Workspace data',955,414,'section');
  button(root,'Load sample week',955,449,140); button(root,'Reset workspace',1107,449,139);
  if(!overlay)return;
  box(root,'Modal scrim',0,0,1440,900,'ink').opacity=.38;
  const modal=frame(root,'Quick actions dialog',443,201,554,407);
  const surface=box(modal,'Dialog surface',0,0,554,407,'white','border',8);
  surface.effects=[{type:'DROP_SHADOW',color:{r:0,g:0,b:0,a:.20},offset:{x:0,y:12},radius:27,spread:0,visible:true,blendMode:'NORMAL'}];
  text(modal,'Quick actions',20,18,'title'); meta(modal,'Esc',534,23,'right');
  box(modal,'Search field',20,62,514,36,'white','border',6); meta(modal,'Search commands or tasks…',30,73);
  const commands=[['Auto-schedule','Shift A'],['Review a disruption','R'],['Create task','N'],['Go to Today','T'],['Open Calendar','C']];
  commands.forEach(([s,key],i)=>{
    const y=114+i*46;
    if(!i)box(modal,'Current suggestion',20,y,514,43,'inset','border',6);
    else line(modal,20,y,514);
    text(modal,s,32,y+13,'row'); meta(modal,key,521,y+14,'right');
  });
  line(modal,20,355,514);
  meta(modal,'↑ ↓  Navigate',20,373); meta(modal,'Return  Run',155,373); meta(modal,'Esc  Close',534,373,'right');
}
settings(); settings(true);

function reviewHeader(name,index,blocked){
  screen(name,index); chrome('Today',true);
  heading(blocked?'Two fixed meetings overlap':'Review schedule changes','New meeting · Monday, 5 October · 14:00–14:45');
}
reviewHeader('07c-overload-triage',2,false);
text(root,'Proposed schedule',244,164,'section');
meta(root,'Before',678,207); meta(root,'After',824,207);
[
  ['Build homepage','Move · Committed','Mon 14:00','Mon 14:45'],
  ['Review type scale','Defer · Flexible','Mon 15:30','Tue 09:30'],
].forEach(([s,kind,before,after],i)=>{
  const y=230+i*63; line(root,244,y,760);
  text(root,s,244,y+12,'row'); meta(root,kind,244,y+35);
  meta(root,before,678,y+22); text(root,after,824,y+21,'row',i?'red':'ink');
});
line(root,244,356,760);
text(root,'2 unchanged',244,374,'row'); meta(root,'Lunch, Design group check-in',388,375);
line(root,244,410,760);
text(root,'Why defer Review type scale?',244,438,'section');
text(root,'Build homepage takes its slot. Tuesday at 09:30 is near your alertness peak.',244,468);
meta(root,'Monday at 16:30 also meets the deadline, with less slack.',244,493);
button(root,'Use Monday 16:30 instead',244,528,195);
vert(root,1028,153,457);
text(root,'Decision',1052,164,'section');
pair(root,'Committed work moved','1 block',1052,1416,210);
pair(root,'Flexible work deferred','1 block',1052,1416,243);
line(root,1052,277,364);
button(root,'Apply changes',1052,301,121,'primary');
button(root,'Keep original plan',1185,301,145);

reviewHeader('07d-replan-blocked',3,true);
text(root,'Meeting overlap',244,164,'section');
text(root,'The current plan is unchanged.',244,191);
const origin=457, ppm=4.75;
box(root,'Overlapping interval',origin+30*ppm,255,30*ppm,90,'task');
for(const [i,s] of ['13:30','14:00','14:30','15:15'].entries()){
  const x=origin+[0,30,60,105][i]*ppm;
  text(root,s,x,230,'meta','secondary','center'); vert(root,x,250,99);
}
text(root,'Client review',244,269,'row'); meta(root,'Existing',244,290);
text(root,'Stakeholder meeting',244,319,'row'); meta(root,'New',244,340);
block(root,'13:30–14:30',origin,260,60*ppm,31,5);
box(root,'New meeting conflict',origin+30*ppm,311,45*ppm,31,'white','red',6);
text(root,'14:00–14:45',origin+30*ppm+7,318,'meta','red');
text(root,'Overlap: 14:00–14:30',244,382,'row','red');
line(root,244,418,760);
text(root,'2 unchanged',244,437,'row'); meta(root,'Lunch, Design group check-in',388,438);
vert(root,1028,153,457);
text(root,'Next available slot',1052,164,'section');
text(root,'14:30–15:15',1052,194,'title');
meta(root,'Monday · 45 minutes',1052,227);
button(root,'Use 14:30–15:15',1052,261,142,'primary');
button(root,'Edit meeting',1206,261,106);
button(root,'Cancel replan',1052,309,113);

await figma.setCurrentPageAsync(figma.root.children.find(p=>p.name==='03-today-focus'));
initial.remove();
return 'Created 14 native desktop frames on seven pages';
