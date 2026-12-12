// Runs AudioConverter's conversion the way its window does (Form1.ThreadHandler2Async): a producer that analyzes each
// file (AudioAnalyzer.AnalyzeFile) and plans its output, a bounded channel, one consumer per thread calling
// FFmpegConverter.Convert into a temporary file that is then moved into place. Prints the wall time of the batch.
//
//   AudioConverterBench <input folder> <output folder> <format> <bitrate kbps> <bitDepth> [threads]
using System.Diagnostics;
using System.Threading.Channels;
using AudioConverter;

if (args.Length < 5)
{
    Console.Error.WriteLine("AudioConverterBench <input> <output> <format> <bitrate> <bitDepth> [threads]");
    return 2;
}
string input = args[0], output = args[1], format = args[2];
int bitrate = int.Parse(args[3]), bitDepth = int.Parse(args[4]);
int threads = args.Length > 5 ? int.Parse(args[5]) : Environment.ProcessorCount;
string[] extensions = { ".mp3", ".flac", ".wav", ".m4a", ".aac", ".ogg", ".opus", ".wma", ".aiff", ".aif", ".alac", ".ape", ".wv" };

FFmpegConverter.Initialize();
var sw = Stopwatch.StartNew();
var files = Directory.EnumerateFiles(input, "*", SearchOption.AllDirectories)
    .Where(f => extensions.Contains(Path.GetExtension(f).ToLowerInvariant())).ToList();
var preset = OutputPresetCatalog.Get(format);
var resolver = new OutputPathResolver();
var reserved = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
var channel = Channel.CreateBounded<(string In, OutputPathResult Out, AudioInfo? Info)>(new BoundedChannelOptions(Math.Max(1, threads * 4)) { SingleWriter = true, FullMode = BoundedChannelFullMode.Wait });
int ok = 0, failed = 0;
long outBytes = 0;
var consumers = Enumerable.Range(0, threads).Select(_ => Task.Run(async () =>
{
    await foreach (var job in channel.Reader.ReadAllAsync())
    {
        Directory.CreateDirectory(Path.GetDirectoryName(job.Out.FinalOutputPath)!);
        var request = new ConversionRequest(job.In, job.Out.TemporaryOutputPath, format, bitrate,
            job.Info != null && job.Info.SampleRate > 0 ? job.Info.SampleRate : 44100, bitDepth, AudioChannelMode.Preserve, true, false, job.Info);
        var result = FFmpegConverter.Convert(request, null, CancellationToken.None);
        if (result.Success && File.Exists(job.Out.TemporaryOutputPath))
        {
            File.Move(job.Out.TemporaryOutputPath, job.Out.FinalOutputPath, overwrite: true);
            File.SetLastWriteTime(job.Out.FinalOutputPath, File.GetLastWriteTime(job.In));
            Interlocked.Add(ref outBytes, new FileInfo(job.Out.FinalOutputPath).Length);
            Interlocked.Increment(ref ok);
        }
        else
        {
            Interlocked.Increment(ref failed);
            Console.Error.WriteLine($"{job.In}: {result.ErrorMessage}");
        }
    }
})).ToArray();
var producer = Task.Run(async () =>
{
    foreach (var file in files)
    {
        var info = AudioAnalyzer.AnalyzeFile(file);
        var outPath = resolver.Resolve(new OutputPathRequest(file, Path.GetFileName(file), output, preset.Extension, false, ExistingFilePolicy.AutoRename, reserved));
        reserved.Add(outPath.FinalOutputPath);
        await channel.Writer.WriteAsync((file, outPath, info));
    }
    channel.Writer.Complete();
});
await Task.WhenAll(consumers.Append(producer));
sw.Stop();
Console.WriteLine($"AudioConverter: {ok} converted, {failed} failed in {sw.Elapsed.TotalSeconds:F3} s; {outBytes / 1048576.0:F1} MB out");
return failed > 0 ? 1 : 0;
