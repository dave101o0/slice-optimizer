from draw import parse,COL
from PIL import Image,ImageDraw
import glob
W=Image.new('RGB',(1600,1600),(20,30,28));d=ImageDraw.Draw(W);k=800/270
for i in range(4):
    f=f'v4/out/200头-plate{i+1}-balanced.gcode';o=parse(f,999);ox,oy=(i%2)*800,(i//2)*800
    # all model lines as shadow, then first layer
    for q in o:
        if q[2] in('Outer wall','Overhang wall') and q[0]%6==0:d.line((ox+q[4]*k,oy+800-q[5]*k,ox+q[6]*k,oy+800-q[7]*k),fill=(120,120,130))
    for q in o:
        if q[0]==0:d.line((ox+q[4]*k,oy+800-q[5]*k,ox+q[6]*k,oy+800-q[7]*k),fill=COL.get(q[2],(255,255,255)),width=2)
    d.text((ox+8,oy+8),f'plate {i+1}',fill='white');d.rectangle((ox,oy,ox+799,oy+799),outline=(80,80,80))
W.save('fail/lay.png')
