#!/usr/bin/python3
import json,os,socket,sys
args=sys.argv[1:]
path=next(a.split('=',1)[1] for a in args if a.startswith('--input-ipc-server='))
af=next((a for a in args if a.startswith('--af=')),None)
assert af is None or af=='--af=@music-bass:lavfi=[bass=g=5:f=110:t=q:w=0.7]'
s=socket.socket(socket.AF_UNIX);s.bind(path);s.listen(4)
props={'pid':os.getpid(),'pause':False,'volume':int(next(a.split('=')[1] for a in args if a.startswith('--volume='))),'playback-time':12,'duration':120}
while True:
 c,_=s.accept()
 with c:
  f=c.makefile('rwb',buffering=0)
  for line in f:
   req=json.loads(line);cmd=req['command'];data=None
   if cmd[0]=='get_property':data=props.get(cmd[1])
   elif cmd[0]=='set_property':props[cmd[1]]=cmd[2]
   elif cmd[0]=='seek':props['playback-time']+=cmd[1]
   f.write((json.dumps({'request_id':req['request_id'],'error':'success','data':data})+'\n').encode())
