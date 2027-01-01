# Starts a program on a separate, invisible Windows desktop, so a test never
# shows a window or takes the keyboard. Prints the process id, then waits.
param([Parameter(Mandatory)][string]$Program)
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class Hidden {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Startup {
    public int cb; public string reserved; public string desktop; public string title;
    public int x, y, xSize, ySize, xChars, yChars, fill, flags; public short show, reserved2;
    public IntPtr reserved3, input, output, error; }
  [StructLayout(LayoutKind.Sequential)] struct Info { public IntPtr process, thread; public int pid, tid; }
  [DllImport("user32", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr mode, int flags, uint access, IntPtr security);
  [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool CreateProcess(string app, string line, IntPtr a, IntPtr b, bool inherit, int flags, IntPtr env, string cwd, ref Startup s, out Info i);
  [DllImport("kernel32")] static extern int WaitForSingleObject(IntPtr handle, int ms);
  public static void Run(string program) {
    string name = "edgetoss-tests";
    if (CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero) == IntPtr.Zero)
      throw new System.ComponentModel.Win32Exception();
    var s = new Startup(); s.cb = Marshal.SizeOf(typeof(Startup)); s.desktop = name; Info i;
    if (!CreateProcess(program, null, IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, null, ref s, out i))
      throw new System.ComponentModel.Win32Exception();
    Console.WriteLine(i.pid); WaitForSingleObject(i.process, -1);
  }
}
'@
[Hidden]::Run($Program)
