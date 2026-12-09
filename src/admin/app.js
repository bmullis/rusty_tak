'use strict';
const el = id => document.getElementById(id);
let token = '';
function lock() { token=''; el('token').value=''; el('workspace').hidden=true; el('users').replaceChildren(); el('user').replaceChildren(); }
async function api(path, method='GET', body) {
  const response=await fetch('/admin/api/'+path,{method,headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:body?JSON.stringify(body):undefined,credentials:'omit'});
  if(!response.ok) {
    if(response.status===401 || response.status===403) lock();
    throw new Error(response.status===403?'Access denied. An administrator role is required.':response.status===401?'Authentication failed. Enter a valid operator token.':'Request rejected. Check the unique username, certificate, existing group and user state.');
  }
  return response.status===204?null:response.json();
}
async function refresh() {
  const users=await api('users');
  el('workspace').hidden=false;
  el('users').replaceChildren(); el('user').replaceChildren();
  for(const user of users) {
    const option=document.createElement('option');option.value=user.name;option.textContent=user.name;el('user').append(option);
    const row=document.createElement('article');row.className='user';
    const title=document.createElement('strong');title.textContent=user.name+' · '+(user.enabled?'Enabled':'Disabled');row.append(title);
    const id=document.createElement('code');id.textContent=user.id;row.append(id);
    for(const group of user.groups) {const badge=document.createElement('span');badge.className='badge';badge.textContent=group.name+' · '+[group.send?'IN (send)':'',group.receive?'OUT (receive)':''].filter(Boolean).join(' + ');row.append(badge);}
    if(!user.groups.length){const p=document.createElement('p');p.textContent='No group access';row.append(p);}
    el('users').append(row);
  }
  if(!users.length)el('users').textContent='No local users yet. Create the first user above.';
}
function action(id,fn) {el(id).addEventListener('submit',async event=>{event.preventDefault();const button=event.submitter;button.disabled=true;try{await fn();}catch(error){el('status').textContent=error.message;}finally{button.disabled=false;}});}
action('login',async()=>{token=el('token').value;el('token').value='';await refresh();el('status').textContent='Administrator access verified.';});
action('create',async()=>{await api('users','POST',{name:el('name').value,certificate:el('certificate').value});el('create').reset();await refresh();el('status').textContent='Local user created. Assign group access to enable delivery.';});
action('groups',async()=>{await api('groups','PUT',{name:el('user').value,group:el('group').value,mode:el('mode').value});await refresh();el('status').textContent='Group access saved. Reconnect the client to verify delivery.';});
el('logout').onclick=()=>{lock();el('status').textContent='Console locked.';};
el('refresh').onclick=async()=>{try{await refresh();el('status').textContent='Registry refreshed.';}catch(error){el('status').textContent=error.message;}};
