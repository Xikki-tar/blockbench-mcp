#!/usr/bin/env python3
"""Aspect-aware pixel art converter with quality-constrained automatic sizing. Requires Pillow."""
import argparse
import math
from dataclasses import dataclass, asdict
import json
from PIL import ImageDraw, ImageFont
try:
    import numpy as np
except ImportError:
    np = None
from pathlib import Path
from PIL import Image, ImageOps, ImageFilter, ImageChops, ImageStat

EXTENSIONS = {'.png', '.jpg', '.jpeg', '.webp', '.bmp', '.tif', '.tiff', '.gif'}
FILTERS = {"adaptive": None}
FILTERS.update({name.lower(): getattr(Image.Resampling, name) for name in ('NEAREST','BOX','BILINEAR','BICUBIC','LANCZOS')})

def size_arg(value):
    try:
        parts = [int(x) for x in value.lower().split('x')]
        if len(parts) == 1: parts *= 2
        if len(parts) != 2 or not all(1 <= x <= 8192 for x in parts): raise ValueError
        return tuple(parts)
    except ValueError:
        raise argparse.ArgumentTypeError('Use 128 or 128x256 (1..8192).')

def bounded_size(original, bounds):
    w, h = original
    scale = min(bounds[0]/w, bounds[1]/h)
    return max(1, round(w*scale)), max(1, round(h*scale))

NEAR = Image.Resampling.NEAREST


def grid_factor(im):
    """Greatest common divisor of coordinates where adjacent RGBA pixels differ."""
    w, h = im.size
    g = math.gcd(w, h)
    if g <= 1:
        return 1
    for axis in (0, 1):
        a = im if axis == 0 else im.transpose(Image.Transpose.TRANSPOSE)
        x, y = a.size
        diff = ImageChops.difference(a.crop((1, 0, x, y)), a.crop((0, 0, x-1, y)))
        for channel in diff.split():
            for i, changed in enumerate(channel.getprojection()[0], 1):
                if changed:
                    g = math.gcd(g, i)
                    if g == 1:
                        return 1
    native = im.resize((w//g, h//g), NEAR)
    return g if native.resize(im.size, NEAR).tobytes() == im.tobytes() else 1


def adaptive(im, size):
    # Keep sampled colors on flat areas and hard edges. In mixed blocks,
    # use a coverage-dependent compromise to avoid deleting thin details.
    sample = im.resize(size, NEAR)
    mean = im.resize(size, Image.Resampling.BOX)
    diff = ImageChops.difference(sample.convert('RGB'), mean.convert('RGB'))
    delta = ImageChops.lighter(diff.getchannel(0), diff.getchannel(1))
    delta = ImageChops.lighter(delta, diff.getchannel(2))
    mask = delta.point(lambda v: min(185, max(0, (v-3)*6)))
    result = Image.composite(mean, sample, mask)
    result.putalpha(sample.getchannel('A'))
    return result


def quantize(im, count, dither):
    rgb = im.convert('RGB')
    if rgb.getcolors(count) is not None:
        return im
    pal = rgb.quantize(colors=count, method=Image.Quantize.MEDIANCUT)
    if dither:
        pal = rgb.quantize(palette=pal, dither=Image.Dither.FLOYDSTEINBERG)
    rgb = pal.convert('RGB')
    if im.mode == 'RGBA':
        rgb.putalpha(im.getchannel('A'))
    return rgb


def convert(im, bounds, args):
    size = bounded_size(im.size, bounds)
    method = FILTERS[args.filter] if max(size) < max(im.size) else NEAR
    reduced = adaptive(im, size) if method is None else im.resize(size, method)
    alpha = reduced.getchannel('A')
    rgb = reduced.convert('RGB')
    if args.sharpen and method != NEAR:
        rgb = rgb.filter(ImageFilter.UnsharpMask(0.7, args.sharpen, 3))
    if alpha.getextrema()[0] < 255:
        rgb.putalpha(alpha if args.preserve_alpha else
                     alpha.point(lambda x: 255 if x >= args.alpha_threshold else 0))
    return quantize(rgb, args.colors, args.dither) if args.colors else rgb


@dataclass(frozen=True)
class Loss:
    rmse: float
    local_rmse: float
    ssim: float
    edge: float

    @property
    def cost(self):
        # Heuristic quality curve, not a probability.
        return .45*(1-self.ssim) + .25*(1-self.edge) + .30*self.rmse/100

    def severity(self, args):
        return max(self.rmse/args.max_error, self.local_rmse/args.max_local_error)

    def passes(self, args):
        return self.severity(args) <= 1

    def __str__(self):
        return (f'RMSE={self.rmse:.3f}% local={self.local_rmse:.3f}% '
                f'SSIM={self.ssim:.4f} edge={self.edge:.4f}')


def edges(gray):
    w, h = gray.size
    right = ImageChops.offset(gray, -1, 0)
    down = ImageChops.offset(gray, 0, -1)
    right.paste(gray.crop((w-1, 0, w, h)), (w-1, 0))
    down.paste(gray.crop((0, h-1, w, h)), (0, h-1))
    return ImageChops.lighter(ImageChops.difference(gray, right),
                              ImageChops.difference(gray, down))


def moments(gray, block):
    # Non-overlapping windows, padded by replication on the right and bottom.
    w, h = gray.size
    W, H = math.ceil(w/block)*block, math.ceil(h/block)*block
    if np is not None:
        a = np.pad(np.asarray(gray, dtype='float64'), ((0,H-h),(0,W-w)), mode='edge')
        a = a.reshape(H//block, block, W//block, block)
        return a.mean((1,3)), (a*a).mean((1,3))
    pad = Image.new('L', (W,H))
    pad.paste(gray)
    if W>w:
        pad.paste(gray.crop((w-1,0,w,h)).resize((W-w,h), NEAR), (w,0))
    if H>h:
        pad.paste(pad.crop((0,h-1,W,h)).resize((W,H-h), NEAR), (0,h))
    means, squares = [], []
    for y in range(0,H,block):
        for x in range(0,W,block):
            data = pad.crop((x,y,x+block,y+block)).tobytes()
            means.append(sum(data)/len(data))
            squares.append(sum(v*v for v in data)/len(data))
    return means, squares


def ssim_term(mx, xx, my, yy, dd):
    var = xx-mx*mx + yy-my*my
    twice_cov = xx+yy-dd-2*mx*my
    return ((2*mx*my+6.5025)/(mx*mx+my*my+6.5025) *
            (twice_cov+58.5225)/(var+58.5225))


class Quality:
    def __init__(self, source):
        self.size = source.size
        self.transparent = source.getchannel('A').getextrema()[0] < 255
        w, h = self.size
        nx, ny = min(8,w), min(8,h)
        self.tiles = [(x*w//nx,y*h//ny,(x+1)*w//nx,(y+1)*h//ny)
                      for y in range(ny) for x in range(nx)]
        self.block = max(8, math.ceil(max(w,h)/256))
        self.refs = []
        for image in self.views(source):
            gray = image.convert('L')
            self.refs.append((image, gray, edges(gray), moments(gray,self.block)))

    def views(self, image):
        if not self.transparent:
            return [image.convert('RGB')]
        return [Image.alpha_composite(Image.new('RGBA',self.size,bg),
                                      image.convert('RGBA')).convert('RGB')
                for bg in ('black','white')]

    def measure(self, result):
        restored = result.resize(self.size, NEAR)
        glob = local = 0.
        ssim = edge = 1.
        for (ref, gray, grad, stats), img in zip(self.refs, self.views(restored)):
            diff = ImageChops.difference(ref,img)
            if diff.getbbox() is None:
                continue
            if np is not None:
                sq = np.square(np.asarray(diff), dtype=np.float32)
                total = float(sq.mean(dtype=np.float64))
                worst = max(float(sq[y:b,x:r].mean(dtype=np.float64))
                            for x,y,r,b in self.tiles)
            else:
                def mse(d):
                    return sum(ImageStat.Stat(d).sum2)/(3*d.width*d.height)
                total = mse(diff)
                worst = max(mse(diff.crop(t)) for t in self.tiles)
            glob = max(glob, math.sqrt(total)*100/255)
            local = max(local, math.sqrt(worst)*100/255)
            other = img.convert('L')
            other_grad = edges(other)
            gap = ImageStat.Stat(ImageChops.difference(grad,other_grad)).sum[0]
            norm = ImageStat.Stat(grad).sum[0]+ImageStat.Stat(other_grad).sum[0]
            edge = min(edge, 1-gap/max(1,norm))
            mx, xx = stats
            my, yy = moments(other,self.block)
            _, dd = moments(ImageChops.difference(gray,other),self.block)
            if np is None:
                score = sum(ssim_term(*v) for v in zip(mx,xx,my,yy,dd))/len(mx)
            else:
                score = float(ssim_term(mx,xx,my,yy,dd).mean())
            ssim = min(ssim, score)
        return Loss(glob, local, ssim, edge)


def choose(curve, args):
    passing = [(n,l) for n,l in sorted(curve.items()) if l.passes(args)]
    if not passing:
        return min(curve,key=lambda n:(curve[n].severity(args),curve[n].cost,n))
    if args.mode == 'compact':
        return passing[0][0]
    # Pareto frontier, then maximum vertical distance from normalized chord.
    front = []
    for n, loss in passing:
        if not front or loss.cost < front[-1][1]:
            front.append((n,loss.cost))
    if len(front)<3:
        return front[0][0]
    a, high = front[0]
    b, low = front[-1]
    def gain(t):
        return (high-t[1])/(high-low)-(t[0]-a)/(b-a)
    knee = max(front,key=gain)
    if gain(knee) < .02:
        # Without a pronounced elbow, choose the point nearest the ideal corner.
        knee = min(front,key=lambda t: math.hypot((t[1]-low)/(high-low),(t[0]-a)/(b-a)))
    return knee[0]


def search(im, q, args, factor):
    end = min(max(im.size), args.auto_max or 8192)
    start = min(args.auto_min,end)
    native = max(im.size)//factor
    curve = {}
    def test(n):
        if n not in curve:
            curve[n] = q.measure(convert(im,(n,n),args))
    if factor>1 and start<=native<=end:
        test(native)
        if curve[native].rmse == 0:
            return native,curve
    step = args.auto_step or max(1,math.ceil((end-start)/64))
    for n in sorted(set(range(start,end+1,step)) | {end}):
        test(n)
        if args.mode=='compact' and curve[n].passes(args):
            break
    if step>1 and not args.auto_step:
        first = min((n for n,l in curve.items() if l.passes(args)),default=end)
        for center in {choose(curve,args),first}:
            for n in range(max(start,center-step),min(end,center+step)+1,max(1,step//12)):
                test(n)
    return choose(curve,args),curve


def palette(im, loss, q, args):
    if args.auto_palette and loss.rmse > 0 and loss.passes(args):
        for count in (8,16,24,32,48,64,96,128,192,256):
            variant = quantize(im,count,args.dither)
            if variant is im:
                break
            score = q.measure(variant)
            if (score.passes(args) and score.ssim >= loss.ssim-.005
                    and score.edge >= loss.edge-.02 and score.rmse <= loss.rmse+.25):
                return variant,score
    return im,loss


def compare(rows, size, path):
    w,h = size
    scale = min(3,1200/w,640/h)
    W,H = max(1,round(w*scale)),max(1,round(h*scale))
    width = max(W+32,610)
    sheet = Image.new('RGB',(width,16+len(rows)*(H+56)), '#161b23')
    draw = ImageDraw.Draw(sheet)
    try:
        font = ImageFont.truetype('DejaVuSans.ttf',15)
    except OSError:
        font = ImageFont.load_default()
    for i,(name,im,loss) in enumerate(rows):
        y = 16+i*(H+56)
        label = f'{name}   {im.width} x {im.height}'
        if loss:
            label += f'     RMSE {loss.rmse:.2f}%     SSIM {loss.ssim:.4f}     Edge {loss.edge:.3f}'
        draw.text((16,y),label,font=font,fill='#dce6f3')
        panel = im.convert('RGBA').resize(size,NEAR).resize((W,H),NEAR)
        sheet.paste(panel,((width-W)//2,y+26),panel.getchannel('A'))
    sheet.save(path)


def process(im,src,out,args):
    q = Quality(im)
    prefix = f'{src.stem}_{src.suffix[1:].lower()}'
    factor = grid_factor(im) if args.detect_grid else 1
    if args.detect_grid:
        print(f'{src.name}: exact grid factor {factor}x')
    rows = [('Original',im,None)]
    report = dict(source=src.name,size=im.size,grid=factor if args.detect_grid else None,
                  mode=args.mode,filter=args.filter,limits=[args.max_error,args.max_local_error],
                  results=[],curve={})
    def emit(tag,bounds):
        result = convert(im,bounds,args)
        result,loss = palette(result,q.measure(result),q,args)
        w,h = result.size
        dst = out/f'{prefix}_{tag}_{w}x{h}.png'
        if dst.resolve()==src.resolve():
            raise ValueError('Output equals source')
        save_result(result,dst,args)
        colors = result.convert('RGB').getcolors(256)
        count = len(colors) if colors else '>256'
        status = 'PASS' if loss.passes(args) else 'LIMITS EXCEEDED'
        print(f'{dst.name}  {loss}  colors={count}  {status}')
        rows.append((tag.title(),result,loss))
        report['results'].append(dict(file=dst.name,size=result.size,colors=count,
                                     passed=loss.passes(args),**asdict(loss)))
    if not args.auto_only:
        seen = set()
        for bounds in args.size:
            size = bounded_size(im.size,bounds)
            if size not in seen:
                emit('manual',bounds)
                seen.add(size)
    if args.auto:
        n,curve = search(im,q,args,factor)
        report['curve'] = {k:asdict(v) for k,v in sorted(curve.items())}
        emit('auto',(n,n))
    if args.compare:
        compare(rows,im.size,out/f'{prefix}_compare.png')
    if args.report:
        (out/f'{prefix}_report.json').write_text(json.dumps(report,indent=2,ensure_ascii=False),encoding='utf-8')


def save_result(result, dst, args):
    result.save(dst, format="PNG")
    if args.preview > 1:
        w, h = result.size
        if w*h*args.preview**2 > 64_000_000:
            print("Preview skipped: too large")
        else:
            result.resize((w*args.preview, h*args.preview), Image.Resampling.NEAREST).save(
                dst.with_name(dst.stem + "_preview.png"))

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('input', type=Path)
    p.add_argument('-o','--output', type=Path, help='Output directory')
    p.add_argument('-s','--size', nargs='+', type=size_arg, default=[(128,128),(256,256)], help='Bounding sizes; default: 128 256')
    p.add_argument('-c','--colors', type=int, default=0, help='0 preserves colors; 2..256 limits palette')
    p.add_argument('--filter', choices=FILTERS, default='adaptive')
    p.add_argument('--sharpen', type=int, default=0, help='Optional sharpening for interpolated reductions, 0..200')
    p.add_argument('--dither', action='store_true')
    p.add_argument('--preview', type=int, default=4)
    p.add_argument('--alpha-threshold', type=int, default=128)
    p.add_argument('--preserve-alpha', action='store_true', help='Keep original alpha levels instead of hardening transparency')
    p.add_argument('--auto', action=argparse.BooleanOptionalAction, default=True, help='Generate a quality-selected variant (default: on)')
    p.add_argument('--auto-only', action='store_true', help='Skip manually selected variants')
    p.add_argument('--max-error', type=float, default=3.0, help='Maximum global RMSE in percent (default: 3)')
    p.add_argument('--max-local-error', type=float, default=8.0, help='Maximum RMSE of any tile in percent (default: 8)')
    p.add_argument('--auto-min', type=int, default=16, help='Minimum long side for search (default: 16)')
    p.add_argument('--auto-max', type=int, help='Maximum long side for search; capped at source size and 8192')
    p.add_argument('--auto-step', type=int, default=0, help='Search stride: 0 adaptive, 1 exhaustive')
    p.add_argument('--mode', choices=['compact','balanced','quality'], default='balanced',
                   help='First passing size, knee of passing curve, or stricter thresholds')
    p.add_argument('--detect-grid', action=argparse.BooleanOptionalAction, default=True,
                   help='Check for exact, aligned square pixel replication')
    p.add_argument('--auto-palette', action='store_true', help='Try 8..256 colors within error budget')
    p.add_argument('--compare', action='store_true', help='Save a same-scale comparison sheet')
    p.add_argument('--report', action='store_true', help='Save JSON metrics and search curve')
    p.add_argument('--no-numpy', action='store_true', help='Use only Pillow')
    args = p.parse_args()
    global np
    if args.no_numpy:
        np = None
    if args.colors and args.auto_palette:
        p.error('Choose either --colors or --auto-palette')
    if args.mode == 'quality':
        args.max_error = min(args.max_error, 1)
        args.max_local_error = min(args.max_local_error, 4)
    print('Metrics:', 'NumPy' if np is not None else 'Pillow')
    if args.colors != 0 and not 2 <= args.colors <= 256: p.error('colors must be 0 or 2..256')
    if not 1 <= args.preview <= 32 or not 0 <= args.sharpen <= 200 or not 0 <= args.alpha_threshold <= 255: p.error('Invalid preview, sharpen or alpha threshold')
    if not (0 < args.max_error <= 100 and 0 < args.max_local_error <= 100):
        p.error('Quality limits must be > 0 and <= 100')
    if not 1 <= args.auto_min <= 8192 or (args.auto_max is not None and not args.auto_min <= args.auto_max <= 8192):
        p.error('Invalid auto size bounds')
    if not 0 <= args.auto_step <= 8192:
        p.error('auto-step must be 0..8192')
    if args.auto_only and not args.auto:
        p.error('--auto-only cannot be combined with --no-auto')
    if not args.input.exists(): p.error('Input not found')
    files = sorted(args.input.iterdir()) if args.input.is_dir() else [args.input]
    files = [f for f in files if f.is_file() and f.suffix.lower() in EXTENSIONS]
    if not files: p.error('No supported images')
    out = args.output or args.input.parent / (args.input.stem + '_pixel_variants')
    if args.input.is_dir() and out.resolve() == args.input.resolve():
        p.error('Use a separate output directory')
    out.mkdir(parents=True, exist_ok=True)
    failed = False
    for src in files:
        try:
            with Image.open(src) as opened:
                im = ImageOps.exif_transpose(opened).convert('RGBA')
            process(im, src, out, args)
        except (OSError, ValueError) as exc:
            failed = True
            print(f'Failed: {src}: {exc}')
    return int(failed)

if __name__ == '__main__':
    raise SystemExit(main())
