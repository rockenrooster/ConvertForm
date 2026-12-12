// Runs Resizer3's conversion the way its window does (Form1.RunConversionAsync): plan every output, split cores
// between file workers and libvips (NetVips.Concurrency = cores / workers), one dedicated thread per worker pulling
// the next file. Prints the wall time of the batch.
//
//   Resizer3Bench <input folder> <output folder> <format> <quality> <percent> <maxW> <maxH> <webpEffort> <pngLevel> [threads]
using System.Collections.Concurrent;
using System.Diagnostics;
using Resizer3;

if (args.Length < 9)
{
    Console.Error.WriteLine("Resizer3Bench <input> <output> <format> <quality> <percent> <maxW|0> <maxH|0> <webpEffort> <pngLevel> [threads]");
    return 2;
}
string input = args[0], output = args[1], format = args[2];
int quality = int.Parse(args[3]);
decimal multiplier = decimal.Parse(args[4]) / 100m;
int maxW = int.Parse(args[5]), maxH = int.Parse(args[6]);
if (maxW <= 0) maxW = int.MaxValue;
if (maxH <= 0) maxH = int.MaxValue;
int webpEffort = int.Parse(args[7]), pngLevel = int.Parse(args[8]);
int threads = args.Length > 9 ? int.Parse(args[9]) : Environment.ProcessorCount;
Process.GetCurrentProcess().PriorityClass = ProcessPriorityClass.BelowNormal;

var sw = Stopwatch.StartNew();
var inputs = InputCollector.Collect(new[] { input });
var options = new ConversionOptions(output, format, false, quality, multiplier, maxW, maxH, webpEffort, pngLevel);
var rejected = new List<FailedFile>();
var jobs = OutputPlanner.Plan(inputs, options, rejected);
var inputsByName = OutputPlanner.IndexByFileName(inputs);
int maxDegree = Math.Clamp(threads, 1, Math.Max(1, jobs.Count));
if (options.UseLibvips)
    NetVips.NetVips.Concurrency = Math.Max(1, Environment.ProcessorCount / maxDegree);
var createdDirs = new ConcurrentDictionary<string, bool>(StringComparer.OrdinalIgnoreCase);
int next = -1, ok = 0, failed = rejected.Count;
long outBytes = 0;
var workers = Enumerable.Range(0, maxDegree).Select(_ => Task.Factory.StartNew(() =>
{
    using var worker = new ConversionWorker(options, createdDirs, inputsByName);
    while (true)
    {
        int i = Interlocked.Increment(ref next);
        if (i >= jobs.Count) break;
        var result = worker.Process(jobs[i], CancellationToken.None);
        if (result.Status == FileStatus.Succeeded) { Interlocked.Increment(ref ok); Interlocked.Add(ref outBytes, result.OutputBytes); }
        else { Interlocked.Increment(ref failed); Console.Error.WriteLine($"{jobs[i].InputPath}: {result.Error}"); }
    }
}, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default)).ToArray();
Task.WaitAll(workers);
sw.Stop();
Console.WriteLine($"Resizer3: {ok} converted, {failed} failed in {sw.Elapsed.TotalSeconds:F3} s; {outBytes / 1048576.0:F1} MB out");
return failed > 0 ? 1 : 0;
