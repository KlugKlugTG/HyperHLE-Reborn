precision highp int;
//EntryPoint blurPS
#define blurPS main
// Separable Gaussian blur

#ifdef GL_ES
precision highp float;
#endif

uniform highp sampler2D _colorTexture;

varying vec2 v_TexCoord0;
varying vec2 v_TexCoord1;
varying vec2 v_TexCoord2;
varying vec2 v_TexCoord3;
varying vec2 v_TexCoord4;

void main()
{
	// 5-tap gaussian weights from http://theinstructionlimit.com/?p=43
	gl_FragColor = 
		texture2D(_colorTexture, v_TexCoord0) * 0.009758 +
		texture2D(_colorTexture, v_TexCoord1) * 0.2058 +
		texture2D(_colorTexture, v_TexCoord2) * 0.5689 +
		texture2D(_colorTexture, v_TexCoord3) * 0.2058 +
		texture2D(_colorTexture, v_TexCoord4) * 0.009758;
}