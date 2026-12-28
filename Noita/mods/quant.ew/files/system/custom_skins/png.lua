-- Strict, bounded PNG validator. Never forward arbitrary file data or metadata.
-- Validate the zlib stream first; retain only ordinary PNG image chunks.
local bit=require("bit")
local ffi=require("ffi")
local band,bxor,rshift=bit.band,bit.bxor,bit.rshift
local M={MAX_BYTES=196608,MAX_PIXELS=524288,MAX_DIM=1024}
local signature="\137PNG\r\n\26\n"
local crc_table={}
for i=0,255 do
    local c=i
    for _=1,8 do c=band(c,1)~=0 and bxor(rshift(c,1),0xedb88320) or rshift(c,1) end
    crc_table[i]=c
end
local function unsigned(n) if n<0 then return n+4294967296 end return n end
function M.crc(s)
    local c=-1
    for i=1,#s do c=bxor(rshift(c,8),crc_table[band(bxor(c,s:byte(i)),255)]) end
    return unsigned(bxor(c,-1))
end
local function u32(s,i)
    local a,b,c,d=s:byte(i,i+3)
    if not d then error("truncated integer",0) end
    return ((a*256+b)*256+c)*256+d
end
local function pack32(v)
    return string.char(math.floor(v/16777216)%256,math.floor(v/65536)%256,math.floor(v/256)%256,v%256)
end
local function make_chunk(t,v) return pack32(#v)..t..v..pack32(M.crc(t..v)) end
local function check(x,msg) if not x then error(msg or "bad image",0) end end
local function huffman(lengths)
    local count,next_code,codes,max={}, {}, {}, 0
    for _,l in ipairs(lengths) do
        check(l>=0 and l<=15,"bad code length")
        if l>0 then count[l]=(count[l] or 0)+1;max=math.max(max,l) end
    end
    local code=0
    for l=1,max do
        code=(code+(count[l-1] or 0))*2
        check(code+(count[l] or 0)<=2^l,"oversubscribed codes")
        next_code[l]=code;codes[l]={}
    end
    for i,l in ipairs(lengths) do if l>0 then
        codes[l][next_code[l]]=i-1;next_code[l]=next_code[l]+1
    end end
    return {codes=codes,max=max}
end
local fixed_l,fixed_d={},{}
for i=0,287 do fixed_l[i+1]=i<144 and 8 or i<256 and 9 or i<280 and 7 or 8 end
for i=1,32 do fixed_d[i]=5 end
fixed_l=huffman(fixed_l);fixed_d=huffman(fixed_d)
local lens={3,4,5,6,7,8,9,10,11,13,15,17,19,23,27,31,35,43,51,59,67,83,99,115,131,163,195,227,258}
local lex={0,0,0,0,0,0,0,0,1,1,1,1,2,2,2,2,3,3,3,3,4,4,4,4,5,5,5,5,0}
local ds={1,2,3,4,5,7,9,13,17,25,33,49,65,97,129,193,257,385,513,769,1025,1537,2049,3073,4097,6145,8193,12289,16385,24577}
local de={0,0,0,0,1,1,2,2,3,3,4,4,5,5,6,6,7,7,8,8,9,9,10,10,11,11,12,12,13,13}
local order={16,17,18,0,8,7,9,6,10,5,11,4,12,3,13,2,14,1,15}
local function inflate(data,expected,row,height)
    check(#data>=6,"short zlib stream")
    local cmf,flg=data:byte(1,2)
    check(cmf%16==8 and math.floor(cmf/16)<=7 and (cmf*256+flg)%31==0 and band(flg,32)==0,"unsupported zlib")
    local pos,bits,acc,last=3,0,0,#data-4
    local function read(n)
        while bits<n do
            check(pos<=last,"truncated deflate")
            acc=acc+data:byte(pos)*2^bits;bits=bits+8;pos=pos+1
        end
        local v=acc%2^n;acc=math.floor(acc/2^n);bits=bits-n;return v
    end
    local function sym(h)
        local c=0
        for l=1,h.max do c=c*2+read(1);local v=h.codes[l][c];if v~=nil then return v end end
        error("invalid deflate code",0)
    end
    local out=ffi.new("uint8_t[?]",expected)
    local written=0
    local function literal(v)
        check(written<expected,"too much image data")
        out[written]=v;written=written+1
    end
    local final=0;local blocks=0
    repeat
        blocks=blocks+1;check(blocks<=4096,"too many deflate blocks")
        final=read(1);local typ=read(2)
        if typ==0 then
            read(bits%8)
            local n,inv=read(16),read(16)
            check(n+inv==65535 and written+n<=expected,"bad stored block")
            for _=1,n do literal(read(8)) end
        else
            local hl,hd=fixed_l,fixed_d
            if typ==2 then
                local nl,nd,nc=read(5)+257,read(5)+1,read(4)+4
                check(nl<=286 and nd<=32,"invalid dynamic header")
                local cl={}
                for i=1,19 do cl[i]=0 end
                for i=1,nc do cl[order[i]+1]=read(3) end
                local ht=huffman(cl);local ll={}
                while #ll<nl+nd do
                    local z=sym(ht)
                    if z<=15 then ll[#ll+1]=z else
                        local n,v
                        if z==16 then check(#ll>0,"invalid repeat");n=read(2)+3;v=ll[#ll]
                        elseif z==17 then n=read(3)+3;v=0
                        elseif z==18 then n=read(7)+11;v=0
                        else error("invalid code length",0) end
                        check(#ll+n<=nl+nd,"too many lengths")
                        for _=1,n do ll[#ll+1]=v end
                    end
                end
                local l,d={},{}
                for i=1,nl do l[i]=ll[i] end
                for i=1,nd do d[i]=ll[nl+i] end
                check(l[257] and l[257]>0,"missing end-of-block")
                hl=huffman(l);hd=huffman(d)
            else check(typ==1,"unknown deflate block") end
            while true do
                local v=sym(hl)
                if v<256 then literal(v)
                elseif v==256 then break
                else
                    local li=v-256;check(lens[li]~=nil,"bad length")
                    local n=lens[li]+read(lex[li])
                    local di=sym(hd)+1;check(ds[di]~=nil,"bad distance")
                    local d=ds[di]+read(de[di])
                    check(d<=written and d<=2^(math.floor(cmf/16)+8) and written+n<=expected,"invalid backreference")
                    for _=1,n do literal(tonumber(out[written-d])) end
                end
            end
        end
    until final==1
    check(written==expected and pos==last+1 and bits<8,"invalid decompressed image size")
    local a,b=1,0
    for i=0,written-1 do
        local v=tonumber(out[i])
        if i%row==0 then check(v<=4,"invalid PNG row filter") end
        a=(a+v)%65521;b=(b+a)%65521
    end
    check(u32(data,last+1)==b*65536+a,"bad zlib checksum")
end

local function validate(s)
    check(type(s)=="string" and #s<=M.MAX_BYTES and s:sub(1,8)==signature,"bad PNG signature or size")
    local p=9;local hdr,plte,trns,ids,w,h,depth,col
    local n=0;local ended=false;local past_id=false
    while p<=#s do
        n=n+1;check(n<=128 and p+11<=#s,"too many PNG chunks")
        local len=u32(s,p);local t=s:sub(p+4,p+7)
        check(len<=M.MAX_BYTES and p+11+len<=#s,"invalid PNG chunk length")
        local data=s:sub(p+8,p+7+len)
        check(M.crc(t..data)==u32(s,p+8+len),"bad PNG CRC")
        if t=="IHDR" then
            check(n==1 and len==13,"invalid PNG header");hdr=data
            w,h=u32(data,1),u32(data,5)
            depth,col=data:byte(9,10)
            local cm,fm,im=data:byte(11,13)
            check(w>0 and h>0 and w<=M.MAX_DIM and h<=M.MAX_DIM and w*h<=M.MAX_PIXELS and cm==0 and fm==0 and im==0,"unsupported PNG dimensions or format")
            local valid=(col==0 and (depth==1 or depth==2 or depth==4 or depth==8)) or (col==3 and (depth==1 or depth==2 or depth==4 or depth==8)) or ((col==2 or col==4 or col==6) and depth==8)
            check(valid,"unsupported PNG color type")
        elseif t=="PLTE" then
            check(hdr and not ids and not plte and len>=3 and len<=768 and len%3==0 and col~=0 and col~=4,"bad palette")
            if col==3 then check(len/3<=2^depth,"bad palette size") end
            plte=data
        elseif t=="tRNS" then
            check(hdr and not ids and not trns and ((col==0 and len==2) or (col==2 and len==6) or (col==3 and plte and len>0 and len<=#plte/3)),"bad transparency")
            trns=data
        elseif t=="IDAT" then
            check(hdr and not ended and not past_id and (col~=3 or plte),"invalid image chunk order")
            ids=ids or {};ids[#ids+1]=data
        elseif t=="IEND" then
            check(ids and len==0 and p+12==#s+1,"invalid PNG end");ended=true
        else
            -- Strip ancillary chunks; reject unknown critical chunks.
            check(hdr and t:match("^[a-z][A-Za-z][A-Za-z][A-Za-z]$"),"unexpected PNG chunk")
        end
        if ids and t~="IDAT" then past_id=true end
        p=p+12+len
    end
    check(ended,"missing end")
    local channels=({[0]=1,[2]=3,[3]=1,[4]=2,[6]=4})[col]
    local row=math.ceil(w*channels*depth/8)+1
    local idat=table.concat(ids)
    inflate(idat,row*h,row,h)
    local clean={signature,make_chunk("IHDR",hdr)}
    if col==3 and plte then clean[#clean+1]=make_chunk("PLTE",plte) end
    if trns then clean[#clean+1]=make_chunk("tRNS",trns) end
    clean[#clean+1]=make_chunk("IDAT",idat);clean[#clean+1]=make_chunk("IEND","")
    return table.concat(clean),w,h
end
function M.clean(s)
    local ok,a,b,c=pcall(validate,s)
    if ok then return a,b,c end
    return nil,a
end
return M
