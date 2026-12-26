import re,sys
from PIL import Image,ImageDraw
# draw all extrusion of given layers for a gcode; prints bbox by type
COL={'Prime tower':(150,150,255),'Support':(0,190,0),'Support interface':(255,0,200),'Support transition':(255,120,220),'Brim':(255,200,0),'Skirt':(120,120,120),'Outer wall':(255,80,0),'Inner wall':(255,160,90),'Bottom surface':(230,40,40)}
def parse(fn,maxz):
    x=y=z=0.;e=0.;rel=True;t='';tool=None;out=[];lay=-1;f=0
    n=re.compile(r'([XYZEFIJ])(-?\d*\.?\d+)')
    for l in open(fn,encoding='utf-8',errors='replace'):
        if l.startswith(';TYPE:'): t=l[6:].strip();continue
        if l.startswith(';LAYER_CHANGE'): lay+=1;continue
        if l.startswith(';Z:'):
            z=float(l[3:]); 
            if z>maxz:break
            continue
        if re.match(r'T\d+\s*$',l): tool=int(l[1:]);continue
        if l[:3] in('G1 ','G0 ','G2 ','G3 '):
            a=dict((k,float(v)) for k,v in n.findall(l.split(';')[0]))
            nx,ny=a.get('X',x),a.get('Y',y);f=a.get('F',f)
            if a.get('E',0)>0 and lay>=0 and (nx,ny)!=(x,y): out.append((lay,z,t,tool,x,y,nx,ny,a['E'],f))
            x,y=nx,ny
    return out
if __name__=='__main__':
    tiles=[]
    for p in (1,2,3,4):
        o=parse(f'fail/p{p}/plate_{p}.gcode',2.0)
        for li in (0,6):
            s=[q for q in o if q[0]==li]
            im=Image.new('RGB',(900,900),(30,45,40));d=ImageDraw.Draw(im)
            for q in s:
                k=900/270
                d.line((q[4]*k,900-q[5]*k,q[6]*k,900-q[7]*k),fill=COL.get(q[2],(255,255,255)),width=2)
            d.text((10,10),f'plate {p} layer {li+1}',fill='white');tiles.append(im)
        by={}
        for q in o:
            if q[0] in(0,):
                b=by.setdefault((q[2],q[3]),[1e9,1e9,-1e9,-1e9,0,set()]);b[0]=min(b[0],q[4],q[6]);b[1]=min(b[1],q[5],q[7]);b[2]=max(b[2],q[4],q[6]);b[3]=max(b[3],q[5],q[7]);b[4]+=q[8];b[5].add(int(q[9]/60))
        print('plate',p);[print('  ',k,[round(v,1) for v in b[:5]],sorted(b[5])) for k,b in by.items()]
    W=Image.new('RGB',(1800,3600));[W.paste(t,((i%2)*900,(i//2)*900)) for i,t in enumerate(tiles)];W.resize((1200,2400)).save('fail/layers.png')
