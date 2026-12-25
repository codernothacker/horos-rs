// Generator for the synthetic archives in this directory.
//
// THIS IS AN EMULATION. The files were not written by Horos. This program
// declares its own `ROI` and `MyPoint` classes with the class names, class
// versions and encode order of Horos (Horos/Sources/ROI.m, MyPoint.m, LGPL-3.0),
// fills them with invented values and archives them with Apple's NSArchiver.
// Versions 12 to 15 belong to OsiriX; their extra fields follow what Horos's
// -[ROI initWithCoder:] reads, not an OsiriX encoder.
//
// Build and run (macOS only), see README.md:
//   clang -fno-objc-arc -Wno-deprecated-declarations -framework AppKit \
//         generate.m -o /tmp/genroi && /tmp/genroi OUTDIR
#import <AppKit/AppKit.h>

enum {
    tMesure = 5, tROI = 6, tOval = 9, tOPolygon = 10, tCPolygon = 11, tAngle = 12,
    tText = 13, tArrow = 14, tPencil = 15, t2DPoint = 19, tPlain = 20, tLayerROI = 24,
    tAxis = 26, tDynAngle = 27, tTAGT = 29, tBall = 30, tOvalAngle = 31
};

@interface MyPoint : NSObject <NSCoding> { @public NSPoint pt; }
@end
@implementation MyPoint
- (id)initWithCoder:(NSCoder *)c { if ((self = [super init])) pt = NSPointFromString([c decodeObject]); return self; }
- (void)encodeWithCoder:(NSCoder *)c { [c encodeObject:NSStringFromPoint(pt)]; }
@end

@interface ROI : NSObject <NSCoding> {
@public
    int version;  // layout to write
    int type;
    NSMutableArray *points, *zPositions;
    NSRect rect;
    NSString *name, *comments;
    int texW, texH, texX, texY;
    NSData *texture, *layer;
    NSColor *layerColor;
    NSString *line[5];
    BOOL isSpline;
    double rotation;
}
@end
@implementation ROI
- (id)init {
    if ((self = [super init])) {
        version = 11;
        points = [[NSMutableArray alloc] init];
        zPositions = [[NSMutableArray alloc] init];
        name = @"Unnamed";
        comments = @"";
    }
    return self;
}
// Only used by the self-check: reads the same number of fields as Horos would.
- (id)initWithCoder:(NSCoder *)c {
    static const int fields[] = {14, 14, 15, 16, 18, 20, 26, 30, 31, 33, 34, 36, 37, 37, 38, 39};
    if ((self = [super init])) {
        version = (int)[c versionForClassName:@"ROI"];
        int n = fields[version];
        for (int i = 0; i < n; i++) {
            id field = [c decodeObject];
            if (i == 2) {
                type = [field intValue];
                if (type == tPlain) n += 9;
                if (type == tLayerROI && version >= 6) n += 1;
                if (type == tOvalAngle && version >= 13) n += 2;
            }
        }
    }
    return self;
}
#define F(x) [c encodeObject:[NSNumber numberWithFloat:(x)]]
#define I(x) [c encodeObject:[NSNumber numberWithInt:(x)]]
#define B(x) [c encodeObject:[NSNumber numberWithBool:(x)]]
#define D(x) [c encodeObject:[NSNumber numberWithDouble:(x)]]
- (void)encodeWithCoder:(NSCoder *)c {
    [c encodeObject:points];
    [c encodeObject:NSStringFromRect(rect)];
    F(type); F(0); F(2); F(0); F(0.5);
    F(65535); F(32639); F(0);
    [c encodeObject:name];
    [c encodeObject:comments];
    F(0.5);
    [c encodeObject:NSStringFromPoint(NSMakePoint(-120.5, 33.25))];
    if (version >= 2) F(0.75);
    if (type == tPlain) {
        I(texW); I(0); I(texH); I(0);
        I(texX); I(texY); I(texX + texW); I(texY + texH);
        [c encodeObject:texture];
    }
    if (version >= 3) [c encodeObject:zPositions];
    if (version >= 4) { F(3); F(-4); }
    if (version >= 5) { I(90); B(NO); }
    if (version >= 6) {
        D(12345.5);
        if (type == tLayerROI) [c encodeObject:layer];
        for (int i = 0; i < 5; i++) [c encodeObject:line[i]];
    }
    if (version >= 7) { B(YES); B(NO); [c encodeObject:layerColor]; B(YES); }
    if (version >= 8) B(NO);
    if (version >= 9) { B(YES); B(YES); }
    if (version >= 10) B(NO);
    if (version >= 11) { B(isSpline); B(isSpline); }
    if (version >= 12) [c encodeObject:@"1.2.3.4.5"];
    if (version >= 13 && type == tOvalAngle) { D(0.25); D(1.5); }
    if (version >= 14) D(rotation);
    if (version >= 15) D(42.5);
}
@end

static ROI *roi(int type, int n, const double *xy) {
    ROI *r = [[[ROI alloc] init] autorelease];
    r->type = type;
    for (int i = 0; i < n; i++) {
        MyPoint *p = [[[MyPoint alloc] init] autorelease];
        p->pt = NSMakePoint(xy[2 * i], xy[2 * i + 1]);
        [r->points addObject:p];
    }
    return r;
}
#define ROIPTS(type, ...) ({ double xy[] = {__VA_ARGS__}; roi(type, sizeof xy / 16, xy); })
static ROI *roiRect(int type, double x, double y, double w, double h) {
    ROI *r = roi(type, 0, NULL);
    r->rect = NSMakeRect(x, y, w, h);
    return r;
}
static ROI *brush(int n) {
    ROI *r = roi(tPlain, 0, NULL);
    r->texW = n; r->texH = n; r->texX = 7; r->texY = 9;
    NSMutableData *d = [NSMutableData dataWithLength:n * n];
    unsigned char *b = [d mutableBytes];
    for (int i = 0; i < n * n; i++) b[i] = (i % n + i / n) % 2 ? 0xFF : 0;
    r->texture = [d retain];
    return r;
}
static NSString *outDir;
static void save(NSString *file, id root) {
    NSData *d = [NSArchiver archivedDataWithRootObject:root];
    [d writeToFile:[outDir stringByAppendingPathComponent:file] atomically:YES];
    NSString *check = @"ok";
    @try { [NSUnarchiver unarchiveObjectWithData:d]; }
    @catch (NSException *e) { check = [NSString stringWithFormat:@"%@: %@", [e name], [e reason]]; }
    printf("%-22s %6lu bytes  NSUnarchiver: %s\n", [file UTF8String], (unsigned long)[d length], [check UTF8String]);
}
static ROI *triangle(int version) {
    ROI *r = ROIPTS(tCPolygon, 10, 10, 20.5, 10, 10, 30.25);
    r->version = version;
    r->name = @"triangle";
    return r;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 2) return 2;
        outDir = [NSString stringWithUTF8String:argv[1]];

        for (int v = 1; v <= 15; v++) {
            [ROI setVersion:v];
            save([NSString stringWithFormat:@"v%02d.bin", v], [NSArray arrayWithObject:triangle(v)]);
        }

        [ROI setVersion:11];
        NSMutableArray *all = [NSMutableArray array];
        [all addObject:ROIPTS(tMesure, 1.5, 2.5, 4.5, 6.5)];
        [all addObject:roiRect(tROI, 10, 20, 30, 40)];
        [all addObject:roiRect(tOval, 50, 60, 10, 5)];
        [all addObject:ROIPTS(tOPolygon, 0, 0, 10, 0, 10, 10, 0.5, 0.5)];
        [all addObject:ROIPTS(tCPolygon, 0, 0, 10, 0, 10, 10)];
        [all addObject:ROIPTS(tAngle, 0, 0, 10, 0, 10, 10)];
        ROI *text = roiRect(tText, 5, 6, 100, 12);
        text->name = @"Gr\u00f6\u00dfe \u65e5\u672c";
        [all addObject:text];
        [all addObject:ROIPTS(tArrow, 1, 2, 3, 4)];
        [all addObject:ROIPTS(tPencil, 0, 0, 5, 1, 6, 6, 1, 5)];
        [all addObject:roiRect(t2DPoint, 12.25, 13.75, 0, 0)];
        [all addObject:brush(16)];
        [all addObject:ROIPTS(tDynAngle, 0, 0, 10, 0, 0, 5, 10, 15)];
        ROI *layer = ROIPTS(tLayerROI, 0, 0, 8, 0, 8, 8, 0, 8);
        layer->layer = [NSData dataWithBytes:"not a real png" length:14];
        layer->layerColor = [NSColor colorWithCalibratedRed:0.25 green:0.5 blue:1 alpha:1];
        [all addObject:layer];
        [all addObject:ROIPTS(tAxis, 0, 0, 1, 1, 2, 2, 3, 3)];
        [all addObject:ROIPTS(tTAGT, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5)];
        save(@"all_types_v11.bin", all);

        ROI *rich = ROIPTS(tOPolygon, 0, 0, 3, 0, 3, 4);
        rich->comments = @"line one\nline two";
        rich->isSpline = YES;
        for (int i = 0; i < 3; i++) [rich->zPositions addObject:[NSNumber numberWithInt:i * 300]];
        for (int i = 0; i < 5; i++) rich->line[i] = [NSString stringWithFormat:@"text %d", i + 1];
        rich->name = nil;
        save(@"rich_v11.bin", [NSArray arrayWithObject:rich]);

        save(@"single_v11.bin", triangle(11));
        save(@"empty.bin", [NSArray array]);
        save(@"long_v11.bin", [NSArray arrayWithObject:brush(200)]);

        // As Horos has them: the pixels of a brush are NSData, and there is no colour.
        ROI *disc = brush(5);
        disc->texture = [NSData dataWithData:disc->texture];
        disc->comments = @"painted";
        // One string is written once, so all of these are different.
        disc->name = @"disc";
        disc->rect = NSMakeRect(1, 1, 1, 1);
        ROI *picture = ROIPTS(tLayerROI, 1, 1, 9, 1, 9, 9, 1, 9);
        picture->layer = [NSData dataWithBytes:"not a real png" length:14];
        picture->comments = @"cut out";
        picture->name = @"picture";
        picture->rect = NSMakeRect(2, 2, 2, 2);
        ROI *curve = ROIPTS(tOPolygon, 300, 300, 303, 300, 303, 304.125);
        curve->isSpline = YES;
        curve->comments = @"long enough not to be kept in the pointer";
        curve->name = @"curve";
        curve->rect = NSMakeRect(3, 3, 3, 3);
        save(@"plain_v11.bin", [NSMutableArray arrayWithObjects:triangle(11), disc, picture, curve, nil]);
        // The files of whole series.
        save(@"series_v11.bin", [NSMutableArray arrayWithObject:[NSMutableArray arrayWithObjects:
            [NSMutableArray arrayWithObjects:triangle(11), curve, nil], [NSMutableArray array],
            [NSMutableArray arrayWithObject:disc], nil]]);

        // Not ROIs: every integer width, reals, nested structs.
        save(@"scalars.bin", [NSArray arrayWithObjects:
            [NSNumber numberWithLongLong:0x1122334455667788LL], [NSNumber numberWithInt:-110],
            [NSNumber numberWithInt:-111], [NSNumber numberWithInt:70000],
            [NSNumber numberWithUnsignedInt:4000000000u], [NSNumber numberWithUnsignedChar:200],
            [NSNumber numberWithDouble:0.1], [NSValue valueWithRect:NSMakeRect(1, 2.5, 3, 4)],
            [NSDictionary dictionaryWithObject:@"v" forKey:@"k"], nil]);

        [ROI setVersion:15];
        ROI *oa = roiRect(tOvalAngle, 50, 60, 10, 5);
        ROI *ball = roiRect(tBall, 50, 60, 10, 5);
        ROI *rotated = roiRect(tROI, 10, 20, 30, 40);
        oa->version = ball->version = rotated->version = 15;
        rotated->rotation = 30;
        save(@"osirix_v15.bin", [NSArray arrayWithObjects:oa, ball, rotated, nil]);
    }
    return 0;
}
