# VA-API decoder inputs

These synthetic streams show eight frames of the FFmpeg test pattern at
320×192. The VP9 stream uses error resilience. Each line in a `.md5` file
is the digest of a software-decoded NV12 frame in presentation order.

```sh
ffmpeg -f lavfi -i testsrc2=s=320x192:r=8:d=1 -pix_fmt yuv420p -threads 3 -c:v libx265 -x265-params pools=2:bframes=2 -f hevc hevc.hevc
ffmpeg -f lavfi -i testsrc2=s=320x192:r=8:d=1 -pix_fmt yuv420p -threads 3 -c:v libvpx-vp9 -speed 4 -error-resilient 1 vp9.ivf
ffmpeg -f lavfi -i testsrc2=s=320x192:r=8:d=1 -pix_fmt yuv420p -threads 1 -f yuv4mpegpipe - | aomenc --ivf --cpu-used=6 --threads=3 --passes=1 --end-usage=q --cq-level=35 -o av1.ivf -
for file in hevc.hevc vp9.ivf av1.ivf
do
  ffmpeg -v error -i "$file" -pix_fmt nv12 -threads 1 -f framemd5 - | awk '!/^#/{print $NF}' > "${file%.*}.md5"
done
```

A separate run on an RTX 5080 with the NVIDIA VA-API driver used
the VP9 command above with error resilience disabled. The first
frame matched software. The following seven differed, with identical
output from this bridge and FFmpeg through the same VA-API device.
The VP9 fixture here covers error-resilient inter frames only.
