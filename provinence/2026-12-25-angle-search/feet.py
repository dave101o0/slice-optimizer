from draw import parse
from PIL import Image,ImageDraw
im=Image.new('RGB',(1600,400),(30,45,40));d=ImageDraw.Draw(im)
for j,n in enumerate(['autoCrit','face15_0','face16_17','now']):
    o=[q for q in parse(f'fail/t/{n}/plate_1.gcode',.25) if q[0]==0 and q[2] not in('Prime tower',)]
    m=[q for q in o if not q[2].startswith('Support') and q[2]!='Brim'];cx=sum(q[4] for q in m)/len(m);cy=sum(q[5] for q in m)/len(m);k=6
    for S in(o,m):
        for q in S:d.line((j*400+200+(q[4]-cx)*k,200-(q[5]-cy)*k,j*400+200+(q[6]-cx)*k,200-(q[7]-cy)*k),fill=(255,80,0) if S is m else (60,110,70),width=2)
    d.text((j*400+8,8),n,fill='white')
im.save('fail/feet.png')
