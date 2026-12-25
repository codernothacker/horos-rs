// Reads ROI files with Apple's NSUnarchiver, by the steps of Horos's own
// -[ROI initWithCoder:] (Horos/Sources/ROI.m, class version 11), and prints what it
// finds. For files that `examples/write_horos_files.rs` has written: it is the same
// reader that Horos uses, but it is not Horos.
//
//   clang -fno-objc-arc -Wno-deprecated-declarations -framework AppKit \
//         read.m -o /tmp/readroi && /tmp/readroi FILE...
#import <AppKit/AppKit.h>

@interface MyPoint : NSObject <NSCoding> { @public NSPoint pt; }
@end
@implementation MyPoint
- (id)initWithCoder:(NSCoder *)c { if ((self = [super init])) pt = NSPointFromString([c decodeObject]); return self; }
- (void)encodeWithCoder:(NSCoder *)c {}
@end

@interface ROI : NSObject <NSCoding> { @public NSMutableString *said; }
@end
@implementation ROI
#define SAY(...) [said appendFormat:__VA_ARGS__]
- (id)initWithCoder:(NSCoder *)c {
    if (!(self = [super init])) return nil;
    said = [[NSMutableString alloc] init];
    SAY(@"version %d", (int)[c versionForClassName:@"ROI"]);
    NSMutableArray *points = [c decodeObject];
    NSRect rect = NSRectFromString([c decodeObject]);
    int type = [[c decodeObject] floatValue];
    SAY(@" type %d rect %g %g %g %g points", type, rect.origin.x, rect.origin.y, rect.size.width, rect.size.height);
    for (MyPoint *p in points) SAY(@" %g,%g", p->pt.x, p->pt.y);
    // An array that can be changed, as Horos adds to it.
    [points addObject:@"one more"];
    [points removeLastObject];
    SAY(@"\n  quartz %g", [[c decodeObject] floatValue]);
    SAY(@" thickness %g", [[c decodeObject] floatValue]);
    SAY(@" fill %g", [[c decodeObject] floatValue]);
    SAY(@" opacity %g", [[c decodeObject] floatValue]);
    float r = [[c decodeObject] floatValue], g = [[c decodeObject] floatValue], b = [[c decodeObject] floatValue];
    SAY(@" color %g %g %g", r, g, b);
    SAY(@" name '%@'", [c decodeObject]);
    SAY(@" comments '%@'", [c decodeObject]);
    float x = [[c decodeObject] floatValue];
    NSPoint origin = NSPointFromString([c decodeObject]);
    SAY(@"\n  spacing %g %g origin %.9g %.9g", x, [[c decodeObject] floatValue], origin.x, origin.y);
    if (type == 20) {
        int v[8];
        for (int i = 0; i < 8; i++) v[i] = [[c decodeObject] intValue];
        NSData *d = [c decodeObject];
        SAY(@" brush %d x %d at %d,%d to %d,%d:", v[0], v[2], v[4], v[5], v[6], v[7]);
        const unsigned char *t = [d bytes];
        if ((int)[d length] != v[0] * v[2]) SAY(@" WRONG LENGTH");
        else for (int j = 0; j < v[2]; j++) {
            SAY(@"\n    ");
            for (int i = 0; i < v[0]; i++) SAY(@"%c", t[i + j * v[0]] ? '#' : '.');
        }
    }
    NSMutableArray *z = [c decodeObject];
    [z addObject:@1];
    [z removeLastObject];
    SAY(@" z %d", (int)[z count]);
    SAY(@" box %g", [[c decodeObject] floatValue]);
    SAY(@" %g", [[c decodeObject] floatValue]);
    SAY(@" calcium %d", [[c decodeObject] intValue]);
    SAY(@" %d", [[c decodeObject] boolValue]);
    SAY(@" group %.17g", [[c decodeObject] doubleValue]);
    if (type == 24) {
        NSImage *image = [[NSImage alloc] initWithData:[c decodeObject]];
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:[image TIFFRepresentation]];
        SAY(@"\n  layer %d x %d, %d samples:", (int)[rep pixelsWide], (int)[rep pixelsHigh], (int)[rep samplesPerPixel]);
        NSUInteger p[5];
        for (int i = 0; i < 4 && i < [rep pixelsWide]; i++) {
            [rep getPixel:p atX:i y:0];
            SAY(@" %d,%d,%d,%d", (int)p[0], (int)p[1], (int)p[2], (int)p[3]);
        }
    }
    for (int i = 0; i < 5; i++) SAY(@"%@", [c decodeObject] ?: @"");
    SAY(@"\n  constant %d", [[c decodeObject] boolValue]);
    SAY(@" colorize %d", [[c decodeObject] boolValue]);
    SAY(@" color %@", [c decodeObject]);
    SAY(@" text %d", [[c decodeObject] boolValue]);
    SAY(@" resize %d", [[c decodeObject] boolValue]);
    SAY(@" selectable %d", [[c decodeObject] boolValue]);
    SAY(@" locked %d", [[c decodeObject] boolValue]);
    SAY(@" aliased %d", [[c decodeObject] boolValue]);
    SAY(@" spline %d", [[c decodeObject] boolValue]);
    SAY(@" has %d", [[c decodeObject] boolValue]);
    return self;
}
- (void)encodeWithCoder:(NSCoder *)c {}
@end

static void show(id root, int depth) {
    if ([root isKindOfClass:[ROI class]]) {
        printf("%*s%s\n", depth, "", [((ROI *)root)->said UTF8String]);
        return;
    }
    printf("%*sarray of %d\n", depth, "", (int)[root count]);
    for (id item in root) show(item, depth + 1);
}

int main(int argc, char **argv) {
    @autoreleasepool {
        for (int i = 1; i < argc; i++) {
            printf("== %s\n", [[[NSString stringWithUTF8String:argv[i]] lastPathComponent] UTF8String]);
            @try { show([NSUnarchiver unarchiveObjectWithFile:[NSString stringWithUTF8String:argv[i]]], 0); }
            @catch (NSException *e) { printf("FAILED %s: %s\n", [[e name] UTF8String], [[e reason] UTF8String]); return 1; }
        }
    }
    return 0;
}
