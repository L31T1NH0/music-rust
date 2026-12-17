#!/usr/bin/env python3
"""End-to-end PTY validation with private HOME/XDG and fake tools; no external API/audio."""
from pathlib import Path
import os,json,pty,fcntl,termios,struct,subprocess,select,signal,tempfile,time,hashlib
ROOT=Path(__file__).resolve().parents[1]
BINARY=Path(os.environ.get('MUSIC_TEST_BINARY', ROOT/'target/release/music'))
BASS='@music-bass:lavfi=[bass=g=5:f=110:t=q:w=0.7]'
FAKE_MPV=r'''#!/usr/bin/python3
import os,sys,json,time,socket
def log(**entry):
 with open(os.environ['MUSIC_TEST_TRACE'],'a') as f:f.write(json.dumps(entry)+'\n')
log(kind='mpv',pid=os.getpid(),args=sys.argv[1:])
time.sleep(float(os.environ.get('MUSIC_TEST_MPV_DELAY','0')))
if os.environ.get('MUSIC_TEST_MPV_FAIL')=='1':sys.exit(3)
path=next(a.split('=',1)[1] for a in sys.argv if a.startswith('--input-ipc-server='))
s=socket.socket(socket.AF_UNIX);s.bind(path);s.listen(4)
props={'pid':os.getpid(),'pause':False,'volume':int(next(a.split('=',1)[1] for a in sys.argv if a.startswith('--volume='))),'playback-time':12,'duration':120}
while True:
 c,_=s.accept()
 with c:
  f=c.makefile('rwb',buffering=0)
  for line in f:
   r=json.loads(line);cmd=r['command'];log(kind='ipc',pid=os.getpid(),command=cmd)
   data=None
   if cmd[0]=='get_property':data=props.get(cmd[1])
   elif cmd[0]=='set_property':props[cmd[1]]=cmd[2]
   elif cmd[0]=='seek':props['playback-time']+=cmd[1]
   f.write((json.dumps({'request_id':r['request_id'],'error':'success','data':data})+'\n').encode())
'''
FAKE_YT=r'''#!/usr/bin/python3
import os,sys,json,time,subprocess,pathlib
def log(**entry):
 with open(os.environ['MUSIC_TEST_TRACE'],'a') as f:f.write(json.dumps(entry)+'\n')
log(kind='yt',pid=os.getpid(),args=sys.argv[1:])
if any('pendente' in a for a in sys.argv):
 child=subprocess.Popen(['sleep','30'])
 log(kind='descendant',pid=child.pid)
 child.wait()
elif any('search30:' in a for a in sys.argv):
 for i in [1,2]:print(json.dumps({'title':'Faixa de teste '+str(i),'uploader':'Artista','duration':180,'webpage_url':'https://example.invalid/'+str(i)}))
else:
 print('music-progress:50%|1 MiB/s|ETA 1',flush=True);time.sleep(.15)
 template=pathlib.Path(sys.argv[sys.argv.index('-o')+1]);p=template.parent/'download.mp3';p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(b'audio');print(str(p),flush=True)
'''
class App:
 def __init__(self,root,extra=None):
  self.root=root;self.trace=root/'trace.jsonl';(root/'bin').mkdir();(root/'tmp').mkdir();(root/'Music').mkdir();(root/'config/music').mkdir(parents=True)
  (root/'config/music/config.json').write_text(json.dumps({'local_dir':str(root/'Music'),'volume':80,'download_format':'mp3'}))
  for name,script in [('mpv',FAKE_MPV),('yt-dlp',FAKE_YT)]:
   p=root/'bin'/name;p.write_text(script);p.chmod(0o755)
  self.env=dict(os.environ,HOME=str(root),XDG_CONFIG_HOME=str(root/'config'),XDG_DATA_HOME=str(root/'data'),TMPDIR=str(root/'tmp'),PATH=str(root/'bin')+':'+os.environ['PATH'],TERM='xterm-256color',MUSIC_TEST_TRACE=str(self.trace))
  self.env.update(extra or {});self.master,self.slave=pty.openpty();self.before=termios.tcgetattr(self.slave);self.resize(100,28);self.output=bytearray()
  self.p=subprocess.Popen([str(BINARY)],stdin=self.slave,stdout=self.slave,stderr=self.slave,env=self.env,start_new_session=True)
  self.until(lambda:b'music' in self.output)
 def resize(self,w,h):
  fcntl.ioctl(self.slave,termios.TIOCSWINSZ,struct.pack('HHHH',h,w,0,0))
 def pump(self,delay=.05):
  end=time.monotonic()+delay
  while time.monotonic()<end:
   r,_,_=select.select([self.master],[],[],max(0,end-time.monotonic()))
   if r:
    try:data=os.read(self.master,65536)
    except OSError:break
    if not data:break
    self.output.extend(data)
 def until(self,predicate,timeout=10):
  deadline=time.monotonic()+timeout
  while not predicate():
   if self.p.poll() is not None:raise AssertionError(('app exited',self.p.returncode,self.output[-2000:]))
   if time.monotonic()>deadline:raise AssertionError(('timeout',self.entries(),self.output[-1600:]))
   self.pump()
 def send(self,data):os.write(self.master,data.encode() if isinstance(data,str) else data);self.pump()
 def entries(self):
  if not self.trace.exists():return []
  out=[]
  for line in self.trace.read_text().splitlines():
   try:out.append(json.loads(line))
   except json.JSONDecodeError:pass
  return out
 def command(self,prefix):return any(e.get('command',[])[:len(prefix)]==prefix for e in self.entries())
 def exited(self):
  end=time.monotonic()+10
  while self.p.poll() is None and time.monotonic()<end:self.pump()
  assert self.p.poll()==0,(self.p.returncode,self.output[-2000:])
  self.pump(.1);assert termios.tcgetattr(self.slave)==self.before,'terminal attributes not restored'
  assert b'\x1b[?1049l' in self.output,'alternate screen not closed'
  assert b'\x1b[?2004l' in self.output,'bracketed paste not disabled'
  assert not list((self.root/'tmp').glob('music-mpv-*')),'mpv socket directory leaked'
  pids={e['pid'] for e in self.entries() if 'pid' in e}
  end=time.monotonic()+3
  while any(Path('/proc',str(p)).exists() for p in pids) and time.monotonic()<end:time.sleep(.03)
  assert not any(Path('/proc',str(p)).exists() for p in pids),('child survived',pids)
 def close(self):
  if self.p.poll() is None:
   self.p.send_signal(signal.SIGTERM)
   try:self.p.wait(timeout=5)
   except subprocess.TimeoutExpired:self.p.kill();self.p.wait()
  for e in self.entries():
   if e.get('kind') in ['mpv','yt']:
    try:os.killpg(e['pid'],signal.SIGKILL)
    except ProcessLookupError:pass
  os.close(self.master);os.close(self.slave)
def normal(root):
 app=App(root)
 try:
  app.send('\x1b[200~água 音楽\x1b]52;c;HACK\x07\x1b[201~')
  assert not app.entries(),'paste must not start search'
  app.send('\r');app.until(lambda:any(e.get('kind')=='yt' for e in app.entries()));app.until(lambda:b'Faixa de teste 1' in app.output)
  args=next(e['args'] for e in app.entries() if e.get('kind')=='yt');assert 'ytsearch30:água 音楽' in args,args
  app.send('1-2\r');app.until(lambda:app.command(['get_property','pid']));app.until(lambda:app.command(['get_property','playback-time']))
  app.send('\x10');app.send(' ');app.until(lambda:app.command(['set_property','pause',True]))
  app.send('\x1b[A');app.until(lambda:app.command(['set_property','volume',85]))
  app.send('\x1b[C');app.until(lambda:app.command(['seek',10,'relative']))
  app.send('S');app.until(lambda:app.command(['af','add',BASS]))
  app.resize(40,10);app.pump(.15);app.resize(120,30);app.pump(.15)
  app.send('\x10');app.send('\x1b');app.send('\x15');app.send('\t');app.send('nova busca\r');app.until(lambda:any('scsearch30:nova busca' in e.get('args',[]) for e in app.entries()));app.pump(.15)
  app.send('d1\r');app.until(lambda:(root/'Music/download.mp3').exists());app.pump(.2)
  app.send('\x1b');app.pump(.1);app.send('\x15');app.send(':fila mover 1 1\r');app.send('\x15');app.send('\r');app.send('q')
  app.until(lambda:len([e for e in app.entries() if e.get('kind')=='mpv'])==2);app.pump(.2)
  newest=[e for e in app.entries() if e.get('kind')=='mpv'][-1];assert '--af='+BASS in newest['args'];assert '--volume=85' in newest['args'];assert not any('alimiter' in a or 'volume=-3dB' in a for a in newest['args'])
  app.send(b'\x03');app.exited()
 finally:app.close()
def cancel_search(root):
 app=App(root)
 try:
  app.send('pendente\r');app.until(lambda:any(e.get('kind')=='descendant' for e in app.entries()));app.send('\x1b');app.pump(.1);app.send(b'\x03');app.exited()
 finally:app.close()
def cancel_loading(root):
 app=App(root,{'MUSIC_TEST_MPV_DELAY':'.5'})
 try:
  app.send('teste\r');app.until(lambda:b'Faixa de teste 1' in app.output);app.send('1\r');app.until(lambda:any(e.get('kind')=='mpv' for e in app.entries()));app.send('\x1b');app.pump(.1);app.p.send_signal(signal.SIGTERM);app.exited()
 finally:app.close()
def failed_player(root):
 app=App(root,{'MUSIC_TEST_MPV_FAIL':'1'})
 try:
  app.send('teste\r');app.until(lambda:b'Faixa de teste 1' in app.output);app.send('1-2\r');app.until(lambda:len([e for e in app.entries() if e.get('kind')=='mpv'])==2);app.pump(.25);app.send(b'\x03');app.exited()
 finally:app.close()
def setup_cli(root):
 env=dict(os.environ,HOME=str(root),XDG_CONFIG_HOME=str(root/'config'),XDG_DATA_HOME=str(root/'data'))
 for _ in range(2):
  p=subprocess.run([str(BINARY),'--sync-setup','https://example.com'],env=env,capture_output=True,text=True,timeout=5);assert p.returncode==0,p.stderr
  path=root/'config/music/config.json';cfg=json.loads(path.read_text());assert path.stat().st_mode&0o777==0o600
  digest=hashlib.sha256(cfg['music_sync']['token'].encode()).hexdigest();assert 'MUSIC_DEVICE_TOKEN_SHA256='+digest in p.stdout;assert cfg['music_sync']['token'] not in p.stdout
  if _==0:first=cfg['music_sync']['token']
  else:assert cfg['music_sync']['token']==first
def init_error(root):
 (root/'bin').mkdir()
 marker=root/'unexpected-job'
 tool=root/'bin/yt-dlp';tool.write_text("#!/bin/sh\\ntouch '"+str(marker)+"'\\n");tool.chmod(0o755)
 env=dict(os.environ,HOME=str(root),XDG_CONFIG_HOME=str(root/'config'),XDG_DATA_HOME=str(root/'data'),PATH=str(root/'bin')+':'+os.environ['PATH'])
 p=subprocess.run([str(BINARY),'sem','terminal'],stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,env=env,start_new_session=True,timeout=5)
 assert p.returncode==1,(p.returncode,p.stderr)
 assert b'panicked' not in p.stderr,p.stderr
 assert not marker.exists(),'startup without TTY spawned a job'
 assert not (root/'config/music/config.json').exists(),'startup failure wrote configuration'
summary=[]
for name,fn in [('fluxo_completo',normal),('cancelar_busca',cancel_search),('cancelar_carregamento_SIGTERM',cancel_loading),('falha_player_avanca_fila',failed_player),('sync_setup_preserva_token',setup_cli),('falha_inicializacao_sem_efeitos',init_error)]:
 with tempfile.TemporaryDirectory(prefix='music-pty-') as d:fn(Path(d))
 summary.append({'case':name,'passed':True});print(name+': OK',flush=True)
print(json.dumps(summary,indent=2))
