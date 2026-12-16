"""Exercise the generated C ABI against independent closed-form solutions."""
import ctypes as c, math, pathlib,sys
from concurrent.futures import ThreadPoolExecutor
lib=c.CDLL(str(pathlib.Path('target/libblood.'+('dylib' if sys.platform=='darwin' else 'so')).resolve()))
F,I,N,P=c.c_float,c.c_uint32,c.c_uint64,c.POINTER(c.c_float)
step=lib.hex_spring_step
step.restype=I
step.argtypes=[P,N]+6*[F]
render=lib.hex_sfx_render
render.restype=I
render.argtypes=[P,N,F,I,F,F]
def check(b):
    w=2*math.pi
    z=1-b if b>=0 else 1/(1+b)
    out=(F*2)()
    for j in range(101):
        t=j/50
        decay=z*w
        if z==1:
            x=1-(1+w*t)*math.exp(-w*t)
            v=w*w*t*math.exp(-w*t)
        else:
            k=w*math.sqrt(abs(1-z*z))
            co,si=(math.cos,math.sin) if z<1 else (math.cosh,math.sinh)
            x=1-math.exp(-decay*t)*(co(k*t)+decay*si(k*t)/k)
            v=w*w*math.exp(-decay*t)*si(k*t)/k
        assert step(out,2,1,b,0,0,1,t)==0
        assert max(abs(out[0]-x),abs(out[1]-v))<1e-5,(b,t,x,v,list(out))
with ThreadPoolExecutor(max_workers=3) as pool:
    list(pool.map(check,[0,.5,-.5]))
assert step(None,2,1,0,0,0,1,.5)==2**32-1
buf=(F*256)()
assert render(buf,256,1000,0,1,.25)==1
assert render(buf,8193,48000,0,1,.25)==2**32-1
def sound(n):
    buf=(F*256)()
    assert render(buf,len(buf),48000,n,1,.25)==0
    assert all(math.isfinite(x) for x in buf) and max(map(abs,buf))>0
    return bytes(buf)
for i in range(21):
    assert sound(i)==sound(i)
print('PASS: C ABI, 303 spring evaluations and 21 repeatable sound effects')
