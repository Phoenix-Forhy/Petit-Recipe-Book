"""
星布谷地 · 菜谱手册 —— 应用图标生成器

用 Pillow 以 4x 超采样绘制，再 Lanczos 缩到目标尺寸，边缘平滑锐利。
设计元素：深绿圆角底（应用主色）+ 金色星星（星布谷地）+ 打开的菜谱 + 爪印记。

输出：
  assets/icon.rgba   256x256 直存 RGBA，供窗口标题栏/任务栏使用（main.rs include_bytes）
  icons/icon.ico     多尺寸 ICO（16/32/48/64/128/256），备用/对齐传统资源
"""
from PIL import Image, ImageDraw, ImageFilter
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent                      # src-tauri
S = 4                                   # 超采样倍率
N = 256 * S                             # 绘制分辨率 1024

# ---- 配色 ----
GREEN_TOP = (58, 110, 88)               # 深绿（上，略亮）
GREEN_BOT = (32, 67, 52)                 # 深绿（下，略暗）
CREAM = (251, 246, 232)                 # 奶白纸页
CREAM_SHADE = (223, 212, 184)           # 纸页阴影/书脊
INK_LINE = (150, 178, 143)              # 页面文字线（浅绿）
GOLD_L = (247, 216, 128)                # 星星亮金
GOLD_D = (208, 145, 52)                 # 星星暗金
GLOW = (255, 226, 150)                  # 星光
PAW = (214, 138, 62)                    # 爪印暖橙
WHITE_A = 26                            # 顶部高光透明度


def lerp(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def rounded_mask(size, radius):
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).rounded_rectangle(
        [0, 0, size[0] - 1, size[1] - 1], radius=radius, fill=255
    )
    return m


def vertical_gradient(size, top, bottom, box=None):
    """在 box 区域内自上而下渐变，区域外透明。"""
    x0, y0, x1, y1 = box or (0, 0, size[0], size[1])
    img = Image.new("RGBA", size, (0, 0, 0, 0))
    px = img.load()
    h = max(1, y1 - y0)
    for y in range(y0, y1):
        c = lerp(top, bottom, (y - y0) / h)
        for x in range(x0, x1):
            px[x, y] = (*c, 255)
    return img


def star_points(cx, cy, r_outer, r_inner, n=5, rot=-90):
    import math
    pts = []
    for i in range(n * 2):
        r = r_outer if i % 2 == 0 else r_inner
        a = math.radians(rot + i * 180 / n)
        pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return pts


def paste_center(base, layer, mask=None):
    base.alpha_composite(layer if mask is None else layer)


def main():
    # 1) 圆角方形深绿底 + 渐变 + 顶部高光
    bg = vertical_gradient((N, N), GREEN_TOP, GREEN_BOT)
    bg.putalpha(rounded_mask((N, N), radius=int(0.22 * N)))
    # 顶部柔和高光
    hl = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    hd = ImageDraw.Draw(hl)
    hd.ellipse([-int(0.35*N), -int(0.75*N), int(1.35*N), int(0.42*N)],
               fill=(255, 255, 255, WHITE_A))
    hl = hl.filter(ImageFilter.GaussianBlur(int(0.06 * N)))
    hl.putalpha(ImageChops_multiply(hl.getchannel("A"), bg.getchannel("A")))
    bg.alpha_composite(hl)

    canvas = bg

    # 2) 星星柔光
    glow = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    scx, scy = int(0.50 * N), int(0.35 * N)
    gd.ellipse([scx-int(0.26*N), scy-int(0.26*N), scx+int(0.26*N), scy+int(0.26*N)],
               fill=(*GLOW, 120))
    glow = glow.filter(ImageFilter.GaussianBlur(int(0.075 * N)))
    canvas.alpha_composite(glow)

    # 3) 金色五角星（渐变填充 + 顶部高光）
    star = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    sd = ImageDraw.Draw(star)
    pts = star_points(scx, scy, int(0.205*N), int(0.088*N))
    sd.polygon(pts, fill=(*GOLD_D, 255))
    # 星面上半部分提亮
    upper = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    ud = ImageDraw.Draw(upper)
    ud.polygon(pts, fill=(*GOLD_L, 255))
    upper.putalpha(ImageChops_lighten_top(upper.getchannel("A"), scy))
    star.alpha_composite(upper)
    # 星边描边提质感
    sd = ImageDraw.Draw(star)
    sd.line(pts + [pts[0]], fill=(255, 239, 190, 210), width=max(1, int(0.006*N)), joint="curve")
    canvas.alpha_composite(star)

    # 4) 菜谱书：先阴影，再左右页 + 书脊 + 文字线
    book_top, book_bot = int(0.56 * N), int(0.83 * N)
    l_x0, l_x1 = int(0.17*N), int(0.487*N)
    r_x0, r_x1 = int(0.513*N), int(0.83*N)

    shadow = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    shd = ImageDraw.Draw(shadow)
    shd.rounded_rectangle([l_x0-int(0.01*N), book_top+int(0.02*N),
                           r_x1+int(0.01*N), book_bot+int(0.03*N)],
                          radius=int(0.035*N), fill=(0, 0, 0, 110))
    shadow = shadow.filter(ImageFilter.GaussianBlur(int(0.022*N)))
    canvas.alpha_composite(shadow)

    bd = ImageDraw.Draw(canvas)
    # 书页
    bd.rounded_rectangle([l_x0, book_top, l_x1, book_bot], radius=int(0.028*N), fill=(*CREAM, 255))
    bd.rounded_rectangle([r_x0, book_top, r_x1, book_bot], radius=int(0.028*N), fill=(*CREAM, 255))
    # 书脊（中缝阴影）
    bd.rectangle([l_x1-int(0.004*N), book_top, r_x0+int(0.004*N), book_bot],
                 fill=(*CREAM_SHADE, 255))
    bd.line([l_x1-int(0.004*N), book_top, l_x1-int(0.004*N), book_bot],
            fill=(*CREAM_SHADE, 255), width=max(1, int(0.004*N)))
    # 页面文字线
    for x0, x1 in [(l_x0+int(0.035*N), l_x1-int(0.035*N)),
                   (r_x0+int(0.035*N), r_x1-int(0.035*N))]:
        lines = [(int(0.61*N), x1-int(0.02*N)),
                 (int(0.67*N), x1),
                 (int(0.73*N), x1-int(0.05*N))]
        for y, xe in lines:
            bd.rounded_rectangle([x0, y, xe, y+int(0.012*N)],
                                 radius=int(0.006*N), fill=(*INK_LINE, 255))

    # 5) 爪印记（盖在右页上，暖橙）
    paw = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    pd = ImageDraw.Draw(paw)
    pcx, pcy = int(0.665*N), int(0.735*N)
    pd.ellipse([pcx-int(0.052*N), pcy-int(0.005*N), pcx+int(0.052*N), pcy+int(0.058*N)],
               fill=(*PAW, 255))
    for dx, dy, r in [(-0.055, -0.048, 0.023), (-0.019, -0.072, 0.024),
                      (0.020, -0.070, 0.024), (0.056, -0.045, 0.022)]:
        tx, ty = pcx+int(dx*N), pcy+int(dy*N)
        rr = int(r*N)
        pd.ellipse([tx-rr, ty-int(rr*0.85), tx+rr, ty+int(rr*0.95)], fill=(*PAW, 255))
    paw = paw.filter(ImageFilter.GaussianBlur(int(0.0015*N)))
    canvas.alpha_composite(paw)

    # 6) 两颗小星点缀
    for sx, sy, sr, alpha in [(int(0.80*N), int(0.20*N), int(0.045*N), 235),
                              (int(0.21*N), int(0.27*N), int(0.030*N), 190)]:
        layer = Image.new("RGBA", (N, N), (0, 0, 0, 0))
        ld = ImageDraw.Draw(layer)
        ld.polygon(star_points(sx, sy, sr, int(sr*0.42)), fill=(*GOLD_L, alpha))
        canvas.alpha_composite(layer)

    # ---- 输出 ----
    icon256 = canvas.resize((256, 256), Image.LANCZOS)
    rgba = icon256.tobytes()
    (HERE / "icon.rgba").write_bytes(rgba)

    ico_dir = ROOT / "icons"
    ico_dir.mkdir(exist_ok=True)
    sizes = [16, 24, 32, 48, 64, 128, 256]
    # Pillow ICO：传入最大尺寸图，由 sizes 指定需要嵌入的尺寸
    icon256.save(ico_dir / "icon.ico", format="ICO",
                 sizes=[(s, s) for s in sizes])

    # 预览（含棋盘底，便于看透明边）
    prev = Image.new("RGBA", (256, 256), (240, 238, 230, 255))
    prev.alpha_composite(icon256)
    prev.save(HERE.parent.parent / "test_icon_preview.png")

    print("写入:", HERE / "icon.rgba", len(rgba), "bytes")
    print("写入:", ico_dir / "icon.ico")


def ImageChops_multiply(a, b):
    from PIL import ImageChops
    return ImageChops.multiply(a, b)


def ImageChops_lighten_top(alpha, cy):
    """保留上半部 alpha，下半部线性衰减（用于星面渐亮）。"""
    px = alpha.load()
    for y in range(alpha.height):
        if y > cy:
            t = max(0.0, 1 - (y - cy) / (alpha.height * 0.32))
            for x in range(alpha.width):
                px[x, y] = int(px[x, y] * t)
    return alpha


if __name__ == "__main__":
    main()
