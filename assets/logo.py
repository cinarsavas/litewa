import numpy as np
from PIL import Image
def render(S, ss=4):
    N=S*ss
    y,x=np.mgrid[0:N,0:N].astype(np.float32)
    u=(x+0.5)/N*2-1; v=(y+0.5)/N*2-1   # -1..1
    img=np.zeros((N,N,4),np.float32)
    # squircle background (superellipse n=5)
    r=0.94
    bg=(np.abs(u/r)**5+np.abs(v/r)**5)<=1
    t=(v+1)/2
    top=np.array([0x2f,0xd8,0x73]); bot=np.array([0x00,0x9e,0x7c])
    col=top[None,None,:]*(1-t[...,None])+bot[None,None,:]*t[...,None]
    img[bg,:3]=col[bg]; img[bg,3]=255
    # chat bubble: circle + tail toward bottom-left
    cx,cy,R=0.0,-0.04,0.58
    bub=((u-cx)**2+(v-cy)**2)<=R*R
    from matplotlib.path import Path
    pts0=np.stack([u.ravel(),v.ravel()],1)
    tail=Path([(-0.46,0.20),(-0.60,0.60),(-0.10,0.50)]).contains_points(pts0).reshape(N,N)
    white=bub|tail
    img[white&bg,:3]=255
    # lightning bolt inside (the "lite"), green
    bolt=[(0.08,-0.40),(-0.22,0.04),(-0.02,0.04),(-0.10,0.34),(0.22,-0.12),(0.02,-0.12),(0.12,-0.40)]
    from matplotlib.path import Path
    p=Path(bolt)
    pts=np.stack([u.ravel(),v.ravel()],1)
    inb=p.contains_points(pts).reshape(N,N)
    img[inb&white,:3]=col[inb&white]
    a=img.reshape(S,ss,S,ss,4)
    # premultiplied average
    rgb=(a[...,:3]*a[...,3:]/255).mean((1,3)); al=a[...,3].mean((1,3))
    out=np.zeros((S,S,4)); m=al>0
    out[m,:3]=rgb[m]/(al[m,None]/255); out[...,3]=al
    return Image.fromarray(np.clip(out,0,255).astype(np.uint8),'RGBA')
big=render(256)
big.save('logo-256.png')
render(32,8).save('logo-32.png')
render(64).save('logo-64.png')
sizes=[16,24,32,48,64,128,256]
big.save('litewa.ico',sizes=[(s,s) for s in sizes])
