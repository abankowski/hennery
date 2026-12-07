import os,json,time,queue,threading,subprocess,signal,tempfile
root=tempfile.mkdtemp(prefix='native-v2-steering-');  home=tempfile.mkdtemp(prefix='claude-native-config-');os.symlink(os.environ['ACP_PROBE_CREDENTIALS'],home+'/.credentials.json')
env=os.environ.copy();env['CLAUDE_CONFIG_DIR']=home
for k in ('CLAUDECODE','CLAUDE_CODE_ENTRYPOINT','CLAUDE_CODE_SSE_PORT'):env.pop(k,None)
print('Evidence directory:',root,flush=True)
err=open(root+'/stderr4.log','w');log=open(root+'/wire4.jsonl','w');q=queue.Queue();start=time.monotonic()
p=subprocess.Popen(['node',os.environ['ACP_PROBE_ADAPTER']],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,text=True,env=env,cwd=root,start_new_session=True)
def record(direction,m):log.write(json.dumps({'t':round(time.monotonic()-start,3),'direction':direction,'message':m})+'\n');log.flush()
def send(m):record('out',m);p.stdin.write(json.dumps(m)+'\n');p.stdin.flush()
def reader():
 for l in p.stdout:
  try:m=json.loads(l)
  except ValueError:continue
  record('in',m);q.put(m)
threading.Thread(target=reader,daemon=True).start();seq=0;events=[]
def request(method,params):
 global seq
 seq+=1;send(dict(jsonrpc='2.0',id=seq,method=method,params=params));return seq
def nextmsg(timeout=1):
 try:m=q.get(timeout=timeout)
 except queue.Empty:return None
 events.append(m)
 if 'method' in m and 'id' in m:send(dict(jsonrpc='2.0',id=m['id'],error={'code':-32601,'message':'unsupported by isolated probe'}))
 return m
def wait(pred,timeout=100):
 end=time.monotonic()+timeout
 while time.monotonic()<end:
  m=nextmsg()
  if m is not None and pred(m):return m
 raise RuntimeError('timeout')
def call(method,params):
 ident=request(method,params);return wait(lambda m:m.get('id')==ident and 'method' not in m)
def text(m):return json.dumps(m)
try:
 print('initialize',call('initialize',{'protocolVersion':2,'info':{'name':'hennery-native-steering-probe','version':'0'},'capabilities':{}}),flush=True)
 new=call('session/new',{'cwd':root,'mcpServers':[]});print('new',new,flush=True);sid=new['result']['sessionId']
 def prompt(s):return request('session/prompt',{'sessionId':sid,'prompt':[{'type':'text','text':s}]})
 first=prompt('Output the integers 1 through 2000, one per line. Do not use tools. Do not abbreviate.')
 print('first_ack',wait(lambda m:m.get('id')==first and 'method' not in m),flush=True)
 wait(lambda m:m.get('params',{}).get('update',{}).get('sessionUpdate')=='agent_message_chunk')
 steer=prompt('New instruction while the command is running: immediately reply exactly STEER_ACK_731, before doing any more work. Do not start another shell command.')
 print('steer_ack',wait(lambda m:m.get('id')==steer and 'method' not in m),flush=True)
 end=time.monotonic()+35
 while time.monotonic()<end:nextmsg()
 print('status',call('session/status',{'sessionId':sid}),flush=True)
 idle=prompt('Reply exactly IDLE_NEW_TURN_932. Do not use tools.')
 print('idle_ack',wait(lambda m:m.get('id')==idle and 'method' not in m),flush=True)
 end=time.monotonic()+12
 while time.monotonic()<end:nextmsg()
 print('final_status',call('session/status',{'sessionId':sid}),flush=True)
 print('close',call('session/close',{'sessionId':sid}),flush=True)
finally:
 os.killpg(p.pid,signal.SIGTERM)
 try:p.wait(timeout=5)
 except subprocess.TimeoutExpired:os.killpg(p.pid,signal.SIGKILL);p.wait()
 log.close();err.close()
