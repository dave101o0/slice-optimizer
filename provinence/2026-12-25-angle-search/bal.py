import json,numpy as np
from geo import load
from scipy.spatial import ConvexHull
V,F,M=load();rots={**json.load(open('fail/rots.json')),**json.load(open('fail/rots2.json'))}
def info(r):
    W=V@np.array(r).T;W=W-[*(W.min(0)+W.max(0))[:2]/2,W[:,2].min()]
    a,b,c=W[F[:,0]],W[F[:,1]],W[F[:,2]];v=np.einsum('ij,ij->i',a,np.cross(b,c));com=((a+b+c)*v[:,None]/4).sum(0)/v.sum()
    g=W[W[:,2]<.25][:,:2];h=ConvexHull(g);out=(h.equations[:,:2]@com[:2]+h.equations[:,2]).max()
    return com.round(1),np.ptp(g,0).round(1),round(float(out),1),np.ptp(W,0).round(1)
for n in('autoCrit','face15_0','face15_1','face16_17','face17_16','now'):
    c,s,o,z=info(rots[n]);print(f'{n:10} com {c} foot size {s} com outside foot by {o} mm; size {z}')
