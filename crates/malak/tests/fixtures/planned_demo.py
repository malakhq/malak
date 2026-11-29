"""Exercise the public recipe bridge from a genuinely unseated native owner."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

sys.dont_write_bytecode=True
sys.path.insert(0,sys.argv[2])
import caller
import board_data as board

os.environ['MALAK_CALLER_RUN'] = str(os.getpid())
root=Path(sys.argv[1]); config=root/'planned-demo'/'board.toml'
names=['first','second','third','fourth','fifth']
plan=[{'role':name,'boards':[str(config)],'name':name,'reader':False} for name in names]
plan.append({'role':'owner','boards':[str(config)],'name':'owner-reader','reader':True})
proof=caller.authorise(config,'demo','demo',['planned-demo-fixture'],owner=True,
    confirmation='start demo',prompt='Type start demo: ',plan=plan,planned_root=root)
assert not config.parent.exists()
config.parent.mkdir(mode=0o700)
state=config.parent/'state'; sockets=config.parent/'s'
config.write_text(f'[board]\nstate = {json.dumps(str(state))}\nsocket_folder = {json.dumps(str(sockets))}\n')
board.malak('--config',config,'board','start','--detach')
cleanup=proof['permits']['cleanup']; ids=[]
try:
    caller.bind_created(config,cleanup)
    caller.use_reader(config,'first')
    enrolled=json.loads(board.malak('--config',config,'enrol','first','--unbound','--grant','lead:send',
        '--json','--out',config.parent/'first.handover').stdout)
    ids.append(enrolled['id'])
    caller.use_reader(config,'owner')
    process=board.current_session()
    viewer=json.loads(board.malak('--config',config,'enrol','owner-reader','--reader-seat','--session',str(process['pid']),
        '--grant','**:get','--grant','rail:read','--grant','briefs:read','--grant','calls:read','--grant','questions:read',
        '--json','--out',config.parent/'owner.handover').stdout)
    ids.append(viewer['id']);os.environ['MALAK_HANDOVER']=viewer['handover']
    command=[board.MALAK_EXE,'--config',str(config),'recipe','worker-start','first','--unbound','--detach','--no-watcher','--','printf','done']
    launch=caller.authorise_launch(config,'first',enrolled['id'],proof['permits']['first'],command)
    # A supervisor launch must not open or authenticate the lead credential.
    lead=state/'lead.handover'; saved=lead.with_name('unused-lead.handover');lead.rename(saved)
    try:
        result=subprocess.run(command,env=os.environ|launch['env'],text=True,capture_output=True,timeout=30)
        assert result.returncode==0,(result.stdout,result.stderr)
        again=subprocess.run(command,env=os.environ|launch['env'],text=True,capture_output=True,timeout=30)
        assert again.returncode!=0 and 'used' in again.stderr,again
        record=state/'launches'/f'{enrolled["id"]}.json'
        deadline=time.monotonic()+30
        while time.monotonic()<deadline:
            if record.exists():
                value=json.loads(record.read_text())
                if value.get('phase') in ('complete','failed'):break
            time.sleep(.05)
        assert value['phase']=='complete',value
        assert value['caller']==proof['caller'],value
        assert value['report_receipt']['position']>0,value
        original=json.loads(board.malak('--config',config,'get','--json','lead',
            str(value['report_receipt']['position']),handover=viewer['handover']).stdout)
        assert original.get('caller')==proof['caller'],original
    finally:
        saved.rename(lead)
    try:
        caller.cleanup(config,cleanup,['not-enrolled'])
        raise AssertionError('unrelated cleanup ID was accepted')
    except board.RecipeError:
        pass
    print('PLANNED DEMO OWNER LAUNCH PASS')
finally:
    caller.cleanup(config,cleanup,ids,stop=True)
    caller.close(config,cleanup)
